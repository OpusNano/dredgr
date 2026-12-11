//! Tree construction of the WHATWG HTML standard ("13.2.6 Tree construction"), building
//! dredgr's arena [`Document`] straight from the tokenizer. Whole documents only (no
//! fragment parsing), no scripting other than the scripting flag's effect on `<noscript>`, no
//! form association. Parse errors are not reported.
//!
//! The spec state followed is the one the pinned html5lib-tests describe (`rig/pins.env`): the
//! `<select>` rules from before the 2025 "relaxed select" change, with `<hr>` in `<select>`.

use super::tokenizer::{Attrs, Doctype, Sink, State, Tag, Tokenizer};
use super::{DOCUMENT, Document, Kind, Name, NodeData, NodeId, Ns, Span};

macro_rules! tags {
    ($($v:ident = $s:literal,)*) => {
        /// Tag names the tree construction rules mention, so they compare as integers.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum T { Other, $($v,)* }
        const TAG_NAMES: &[&str] = &[$($s,)*];
        /// How many tag ids there are (`T::Other` is 0, the known names follow).
        pub(crate) const TAG_COUNT: usize = TAG_NAMES.len() + 1;
        const TAG_VALUES: &[T] = &[$(T::$v,)*];
        impl T {
            /// The id of a lower-case tag name; `T::Other` for a name the rules do not mention.
            #[inline]
            pub(crate) fn of(name: &str) -> T {
                let b = name.as_bytes();
                if b.is_empty() || b.len() > TAG_MAX {
                    return T::Other;
                }
                let mut slot = tag_hash(b);
                loop {
                    let e = &TAG_TABLE[slot];
                    if e.len == 0 {
                        return T::Other;
                    }
                    if usize::from(e.len) == b.len() && super::tokenizer::eq_short(&e.name[..b.len()], b) {
                        return e.tag;
                    }
                    slot = (slot + 1) & (TAG_SLOTS - 1);
                }
            }
            pub(crate) fn name(self) -> Option<&'static str> {
                match self { T::Other => None, $(T::$v => Some($s),)* }
            }
        }
    };
}

tags! {
    A = "a", Abbr = "abbr", Address = "address", AnnotationXml = "annotation-xml", Applet = "applet", Area = "area",
    Article = "article", Aside = "aside", B = "b", Base = "base", Basefont = "basefont", Bgsound = "bgsound", Big = "big",
    Blockquote = "blockquote", Body = "body", Br = "br", Button = "button", Caption = "caption", Center = "center",
    Code = "code", Col = "col", Colgroup = "colgroup", Dd = "dd", Desc = "desc", Details = "details", Dialog = "dialog",
    Dir = "dir", Div = "div", Dl = "dl", Dt = "dt", Em = "em", Embed = "embed", Fieldset = "fieldset",
    Figcaption = "figcaption", Figure = "figure", Font = "font", Footer = "footer", ForeignObject = "foreignobject",
    Form = "form", Frame = "frame", Frameset = "frameset", H1 = "h1", H2 = "h2", H3 = "h3", H4 = "h4", H5 = "h5",
    H6 = "h6", Head = "head", Header = "header", Hgroup = "hgroup", Hr = "hr", Html = "html", I = "i",
    Iframe = "iframe", Image = "image", Img = "img", Input = "input", Keygen = "keygen", Label = "label", Li = "li",
    Link = "link", Listing = "listing", Main = "main", Malignmark = "malignmark", Marquee = "marquee", Math = "math",
    Menu = "menu", Meta = "meta", Mglyph = "mglyph", Mi = "mi", Mn = "mn", Mo = "mo", Ms = "ms", Mtext = "mtext",
    Nav = "nav", Nobr = "nobr", Noembed = "noembed", Noframes = "noframes", Noscript = "noscript", Object = "object",
    Ol = "ol", Optgroup = "optgroup", Option = "option", P = "p", Param = "param", Plaintext = "plaintext",
    Pre = "pre", Rb = "rb", Rp = "rp", Rt = "rt", Rtc = "rtc", Ruby = "ruby", S = "s", Script = "script",
    Search = "search", Section = "section", Select = "select", Small = "small", Source = "source", Span = "span",
    Strike = "strike", Strong = "strong", Style = "style", Sub = "sub", Summary = "summary", Sup = "sup", Svg = "svg",
    Table = "table", Tbody = "tbody", Td = "td", Template = "template", Textarea = "textarea", Tfoot = "tfoot",
    Th = "th", Thead = "thead", Title = "title", Tr = "tr", Track = "track", Tt = "tt", U = "u", Ul = "ul",
    Var = "var", Wbr = "wbr", Xmp = "xmp",
}

/// The deepest an element is put (`html` 1 deep, a template's contents its children): one meant for
/// an element this deep goes into its ancestor one less deep instead (`Builder::capped`), and
/// anything the adoption agency moves deeper is lifted when the parse ends (`Builder::limit_depth`).
const MAXIMUM_DEPTH: usize = 512;

/// Slots of the tag name table (a power of two, about twice the names).
const TAG_SLOTS: usize = 256;
/// The longest known tag name ("annotation-xml", "foreignobject").
const TAG_MAX: usize = 14;

/// The slot a tag name starts probing at: from its length and first and last bytes only (no
/// loop over the name). The multiplier was picked by search so that every known name but one
/// sits in the same 64-byte line as its first slot (at most 3 probes).
#[inline]
const fn tag_hash(b: &[u8]) -> usize {
    let key = b[0] as u32 | (b[b.len() - 1] as u32) << 8 | (b.len() as u32) << 16;
    (key.wrapping_mul(0xF6BA_7DDB) >> 24) as usize & (TAG_SLOTS - 1)
}

/// A slot of [`TAG_TABLE`]: the name, its length (0: empty slot) and its id together, four to
/// a cache line.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct TagSlot {
    name: [u8; TAG_MAX],
    len: u8,
    tag: T,
}

const _: () = assert!(std::mem::size_of::<TagSlot>() == 16);

/// Open addressing with linear probing, built at compile time.
static TAG_TABLE: [TagSlot; TAG_SLOTS] = {
    let mut t = [TagSlot { name: [0; TAG_MAX], len: 0, tag: T::Other }; TAG_SLOTS];
    let mut i = 0;
    while i < TAG_NAMES.len() {
        let name = TAG_NAMES[i].as_bytes();
        assert!(!name.is_empty() && name.len() <= TAG_MAX);
        let mut slot = tag_hash(name);
        while t[slot].len != 0 {
            slot = (slot + 1) & (TAG_SLOTS - 1);
        }
        let mut k = 0;
        while k < name.len() {
            t[slot].name[k] = name[k];
            k += 1;
        }
        t[slot].len = name.len() as u8;
        t[slot].tag = TAG_VALUES[i];
        i += 1;
    }
    t
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InSelect,
    InSelectInTable,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// A start tag as the tree builder sees it: from the tokenizer, or made up by the rules
/// (`Bare`, for implied elements).
#[derive(Clone, Copy)]
struct StartTag<'a> {
    name: &'a str,
    tag: T,
    /// First entry and count of its attributes in the document's attribute table, where the
    /// tokenizer wrote them.
    attrs: (u32, u32),
    self_closing: bool,
}

impl StartTag<'_> {
    fn bare(tag: T) -> StartTag<'static> {
        StartTag { name: tag.name().unwrap_or_default(), tag, attrs: (0, 0), self_closing: false }
    }
}

enum Tok<'a> {
    Start(StartTag<'a>),
    End(T, &'a str),
    Comment(&'a str),
    Doctype(&'a Doctype),
    Eof,
}

/// What a mode did with a token: done, or the token must go through the dispatcher again
/// (usually in another mode).
#[derive(PartialEq, Eq)]
enum Flow {
    Done,
    Again,
}
use Flow::{Again, Done};

/// An entry of the list of active formatting elements: the element, and the element whose
/// token it stands for (itself, or the element it was first made for; attributes never change
/// after creation, so that element's are the token's).
#[derive(Clone, Copy, Debug)]
enum Formatting {
    Marker,
    Element(NodeId, NodeId),
}

#[derive(Clone, Copy, Default)]
struct Info {
    ns: Ns,
    tag: Option<T>,
    /// MathML `annotation-xml` with an HTML `encoding`: an HTML integration point.
    html_annotation: bool,
    /// How deep the element is (`Builder::depth`) while `moves` equals the builder's; 0 unknown.
    depth: u16,
    moves: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quirks {
    No,
    Limited,
    Full,
}

#[derive(Clone, Copy)]
enum Scope {
    Default,
    ListItem,
    Button,
    Table,
    Select,
}

pub(crate) struct Builder {
    doc: Document,
    info: Vec<Info>,
    templates: Vec<(NodeId, NodeId)>,
    /// Elements given a declarative shadow root: a second one is an ordinary template.
    shadow_hosts: Vec<NodeId>,
    open: Vec<NodeId>,
    active: Vec<Formatting>,
    /// At least as deep as the deepest element (`html` 1 deep, a template's contents its
    /// children): past [`MAXIMUM_DEPTH`], [`Builder::finish`] runs [`Builder::limit_depth`].
    deepest: usize,
    /// How many times elements in the tree were moved, modulo 2^16 ([`Builder::moved`]): a depth
    /// known from before is stale.
    moves: u16,
    head: Option<NodeId>,
    form: Option<NodeId>,
    mode: Mode,
    original: Mode,
    template_modes: Vec<Mode>,
    frameset_ok: bool,
    foster: bool,
    scripting: bool,
    quirks: Quirks,
    ignore_lf: bool,
    /// Characters collected in the "in table text" mode, and whether any is not whitespace.
    table_text: String,
    table_text_dirty: bool,
    /// The tokenizer state the last start tag asks for.
    switch_to: Option<State>,
    /// Whether an element took the attributes of the start tag being handled.
    attrs_taken: bool,
}

fn is_ws_str(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'\t' | b'\n' | b'\x0C' | b' '))
}

/// Length of the leading run of whitespace.
fn ws_prefix(s: &str) -> usize {
    s.bytes().position(|b| !matches!(b, b'\t' | b'\n' | b'\x0C' | b' ')).unwrap_or(s.len())
}

/// Every thread's tree builder per-node table from its last parse, for reuse
/// (`super::release_spares`).
static INFO_SPARES: super::spare::Spares<Vec<Info>> = super::spare::Spares::new();

thread_local! {
    static INFO_SPARE: super::spare::Slot<Vec<Info>> = INFO_SPARES.register();
}

/// Frees every thread's kept per-node table.
pub(super) fn release_spares() {
    INFO_SPARES.release();
}

/// Bytes every thread's kept per-node table holds.
pub(super) fn spare_bytes() -> usize {
    INFO_SPARES.sum(|i| i.capacity() * std::mem::size_of::<Info>())
}

/// Parse a whole document.
pub(crate) fn parse(text: &str, scripting: bool) -> Document {
    let text = super::tokenizer::preprocess(text);
    let mut b = Builder::new(scripting, text.len());
    let mut tok = Tokenizer::new(&text);
    tok.run(&mut b);
    b.finish()
}

impl Builder {
    fn new(scripting: bool, input_len: usize) -> Builder {
        let doc = Document::with_capacity(input_len);
        let mut info = super::spare::take(&INFO_SPARE).unwrap_or_default();
        info.reserve(doc.nodes.capacity());
        info.push(Info::default());
        Builder {
            doc,
            info,
            templates: Vec::new(),
            shadow_hosts: Vec::new(),
            open: Vec::with_capacity(32),
            active: Vec::new(),
            deepest: 0,
            moves: 0,
            head: None,
            form: None,
            mode: Mode::Initial,
            original: Mode::Initial,
            template_modes: Vec::new(),
            frameset_ok: true,
            foster: false,
            scripting,
            quirks: Quirks::No,
            ignore_lf: false,
            table_text: String::new(),
            table_text_dirty: false,
            switch_to: None,
            attrs_taken: false,
        }
    }

    fn finish(mut self) -> Document {
        if self.deepest > MAXIMUM_DEPTH {
            self.limit_depth();
        }
        let mut doc = std::mem::replace(
            &mut self.doc,
            Document {
                nodes: Vec::new(),
                templates: Vec::new(),
                strings: String::new(),
                attrs: Vec::new(),
                positions_stale: false,
                doctypes: Vec::new(),
            },
        );
        doc.templates = std::mem::take(&mut self.templates);
        doc.index();
        let mut info = std::mem::take(&mut self.info);
        info.clear();
        super::spare::keep(&INFO_SPARE, info);
        doc
    }

    fn create(&mut self, data: NodeData, info: Info) -> NodeId {
        self.info.push(info);
        self.doc.push_node(data)
    }

    /// [`Builder::create`] and, with a location, insert there.
    #[inline(always)]
    fn create_at(&mut self, data: NodeData, info: Info, at: Option<(NodeId, Option<NodeId>)>) -> NodeId {
        match at {
            Some((parent, None)) => {
                self.info.push(info);
                self.doc.push_child(parent, data)
            }
            Some(at) => {
                let id = self.create(data, info);
                self.insert_at(at, id);
                id
            }
            None => self.create(data, info),
        }
    }

    fn create_element(&mut self, t: &StartTag<'_>, ns: Ns) -> NodeId {
        self.create_element_at(t, ns, None)
    }

    fn create_element_at(&mut self, t: &StartTag<'_>, ns: Ns, at: Option<(NodeId, Option<NodeId>)>) -> NodeId {
        let name = match t.tag {
            T::Other => Name::arena(self.doc.push_str(t.name)),
            known => Name::Known(known),
        };
        let (first, count) = t.attrs;
        self.attrs_taken |= count > 0;
        if ns == Ns::Html {
            return self.finish_element(
                NodeData::Element { name, ns, attrs: (first, count) },
                Info { ns, tag: Some(t.tag), html_annotation: false, ..Info::default() },
                at,
            );
        }
        let html_annotation = ns == Ns::MathMl
            && t.tag == T::AnnotationXml
            && (self.attr_is(t, "encoding", "text/html") || self.attr_is(t, "encoding", "application/xhtml+xml"));
        for i in first as usize..(first + count) as usize {
            // "Adjust MathML attributes" and "adjust SVG attributes" of the HTML standard.
            let n = self.doc.str(self.doc.attrs[i][0]);
            let fixed = match ns {
                Ns::MathMl => (n == "definitionurl").then_some("definitionURL"),
                Ns::Svg => svg_attribute(n),
                Ns::Html | Ns::Xml => None,
            };
            if let Some(fixed) = fixed {
                self.doc.attrs[i][0] = self.doc.push_str(fixed);
            }
        }
        self.finish_element(
            NodeData::Element { name, ns, attrs: (first, count) },
            Info { ns, tag: Some(t.tag), html_annotation, ..Info::default() },
            at,
        )
    }

    /// A start tag token's attributes.
    fn tag_attrs(&self, t: &StartTag<'_>) -> impl Iterator<Item = (&str, &str)> + '_ {
        let (first, count) = t.attrs;
        self.doc.attrs[first as usize..(first + count) as usize]
            .iter()
            .map(|&[n, v]| (self.doc.str(n), self.doc.str(v)))
    }

    fn has_attr(&self, t: &StartTag<'_>, name: &str) -> bool {
        self.tag_attrs(t).any(|(n, _)| n == name)
    }

    /// Whether the attribute is present with this value, compared ASCII case-insensitively.
    fn attr_is(&self, t: &StartTag<'_>, name: &str, value: &str) -> bool {
        self.tag_attrs(t).any(|(n, v)| n == name && v.eq_ignore_ascii_case(value))
    }

    #[inline(always)]
    fn finish_element(&mut self, data: NodeData, info: Info, at: Option<(NodeId, Option<NodeId>)>) -> NodeId {
        let id = self.create_at(data, info, at);
        if info.ns == Ns::Html && info.tag == Some(T::Template) {
            let content = self.create(NodeData::Fragment, Info::default());
            self.templates.push((id, content));
        }
        id
    }

    /// A new element for the token another element was made for (same name, namespace and
    /// attributes; the attribute text is shared). Without attributes its run is `(0, 0)`, so
    /// [`Builder::drop_untaken_attrs`] shortening the table cannot leave it past the end.
    fn clone_element(&mut self, src: NodeId) -> NodeId {
        let data = self.doc.nodes[src].data.clone();
        let data = match data {
            NodeData::Element { name, ns, attrs: (_, 0) } => NodeData::Element { name, ns, attrs: (0, 0) },
            NodeData::Element { name, ns, attrs: (first, count) } => {
                let at = self.doc.attrs.len() as u32;
                self.doc.attrs.extend_from_within(first as usize..(first + count) as usize);
                NodeData::Element { name, ns, attrs: (at, count) }
            }
            other => other,
        };
        let info = Info { depth: 0, ..self.info[src] };
        self.finish_element(data, info, None)
    }

    fn template_contents(&self, id: NodeId) -> NodeId {
        self.templates.iter().find(|&&(t, _)| t == id).map(|&(_, c)| c).expect("every template has contents")
    }

    /// The element a `<template shadowrootmode="open|closed">` becomes the declarative shadow
    /// root of, as HTML's "in head" insertion mode and `attachShadow` have it: the current node
    /// when it is not the root, may host a shadow root and has none yet. That template is then
    /// kept out of the tree with its contents, so selectors do not reach them and the host's
    /// children and text are as if it were not there (Prowlarr 3.1, AngleSharp 1.8.6).
    fn declarative_shadow_host(&self, t: &StartTag<'_>) -> Option<NodeId> {
        if !(self.attr_is(t, "shadowrootmode", "open") || self.attr_is(t, "shadowrootmode", "closed"))
            || self.open.len() < 2
        {
            return None;
        }
        let host = self.current();
        let can_host = self.info[host].ns == Ns::Html
            && match self.tag(host) {
                T::Article
                | T::Aside
                | T::Blockquote
                | T::Body
                | T::Div
                | T::Footer
                | T::H1
                | T::H2
                | T::H3
                | T::H4
                | T::H5
                | T::H6
                | T::Header
                | T::Main
                | T::Nav
                | T::P
                | T::Section
                | T::Span => true,
                T::Other => is_custom_element_name(self.local(host)),
                _ => false,
            };
        (can_host && !self.shadow_hosts.contains(&host)).then_some(host)
    }

    fn detach(&mut self, id: NodeId) {
        self.doc.unlink(id);
        self.moved();
    }

    fn append(&mut self, parent: NodeId, child: NodeId) {
        self.doc.link_before(parent, child, None);
    }

    /// Insert at a location: inside `parent`, before `before` (at the end without one).
    fn insert_at(&mut self, (parent, before): (NodeId, Option<NodeId>), child: NodeId) {
        self.doc.link_before(parent, child, before);
    }

    fn is(&self, id: NodeId, t: T) -> bool {
        let i = self.info[id];
        i.ns == Ns::Html && i.tag == Some(t)
    }

    fn tag(&self, id: NodeId) -> T {
        self.info[id].tag.unwrap_or(T::Other)
    }

    fn local(&self, id: NodeId) -> &str {
        self.doc.name(id)
    }

    /// Whether an element is an HTML element with the tag name of an end tag token.
    fn matches_end(&self, id: NodeId, t: T, name: &str) -> bool {
        self.info[id].ns == Ns::Html
            && if t == T::Other { self.tag(id) == T::Other && self.local(id) == name } else { self.tag(id) == t }
    }

    fn current(&self) -> NodeId {
        *self.open.last().expect("the stack of open elements is not empty")
    }

    fn current_is(&self, t: T) -> bool {
        self.open.last().is_some_and(|&c| self.is(c, t))
    }

    fn special(&self, id: NodeId) -> bool {
        let i = self.info[id];
        let t = i.tag.unwrap_or(T::Other);
        match i.ns {
            Ns::Html => matches!(
                t,
                T::Address
                    | T::Applet
                    | T::Area
                    | T::Article
                    | T::Aside
                    | T::Base
                    | T::Basefont
                    | T::Bgsound
                    | T::Blockquote
                    | T::Body
                    | T::Br
                    | T::Button
                    | T::Caption
                    | T::Center
                    | T::Col
                    | T::Colgroup
                    | T::Dd
                    | T::Details
                    | T::Dir
                    | T::Div
                    | T::Dl
                    | T::Dt
                    | T::Embed
                    | T::Fieldset
                    | T::Figcaption
                    | T::Figure
                    | T::Footer
                    | T::Form
                    | T::Frame
                    | T::Frameset
                    | T::H1
                    | T::H2
                    | T::H3
                    | T::H4
                    | T::H5
                    | T::H6
                    | T::Head
                    | T::Header
                    | T::Hgroup
                    | T::Hr
                    | T::Html
                    | T::Iframe
                    | T::Img
                    | T::Input
                    | T::Keygen
                    | T::Li
                    | T::Link
                    | T::Listing
                    | T::Main
                    | T::Marquee
                    | T::Menu
                    | T::Meta
                    | T::Nav
                    | T::Noembed
                    | T::Noframes
                    | T::Noscript
                    | T::Object
                    | T::Ol
                    | T::P
                    | T::Param
                    | T::Plaintext
                    | T::Pre
                    | T::Script
                    | T::Search
                    | T::Section
                    | T::Select
                    | T::Source
                    | T::Style
                    | T::Summary
                    | T::Table
                    | T::Tbody
                    | T::Td
                    | T::Template
                    | T::Textarea
                    | T::Tfoot
                    | T::Th
                    | T::Thead
                    | T::Title
                    | T::Tr
                    | T::Track
                    | T::Ul
                    | T::Wbr
                    | T::Xmp
            ),
            Ns::MathMl => matches!(t, T::Mi | T::Mo | T::Mn | T::Ms | T::Mtext | T::AnnotationXml),
            Ns::Svg => matches!(t, T::ForeignObject | T::Desc | T::Title),
            Ns::Xml => false,
        }
    }

    fn mathml_text_ip(&self, id: NodeId) -> bool {
        self.info[id].ns == Ns::MathMl && matches!(self.tag(id), T::Mi | T::Mo | T::Mn | T::Ms | T::Mtext)
    }

    fn html_ip(&self, id: NodeId) -> bool {
        let i = self.info[id];
        (i.ns == Ns::MathMl && i.html_annotation)
            || (i.ns == Ns::Svg && matches!(self.tag(id), T::ForeignObject | T::Desc | T::Title))
    }

    fn scope_boundary(&self, id: NodeId, scope: Scope) -> bool {
        let i = self.info[id];
        let t = i.tag.unwrap_or(T::Other);
        let base = || match i.ns {
            Ns::Html => matches!(
                t,
                T::Applet | T::Caption | T::Html | T::Table | T::Td | T::Th | T::Marquee | T::Object | T::Template
            ),
            Ns::MathMl => matches!(t, T::Mi | T::Mo | T::Mn | T::Ms | T::Mtext | T::AnnotationXml),
            Ns::Svg => matches!(t, T::ForeignObject | T::Desc | T::Title),
            Ns::Xml => false,
        };
        match scope {
            Scope::Default => base(),
            Scope::ListItem => base() || (i.ns == Ns::Html && matches!(t, T::Ol | T::Ul)),
            Scope::Button => base() || (i.ns == Ns::Html && t == T::Button),
            Scope::Table => i.ns == Ns::Html && matches!(t, T::Html | T::Table | T::Template),
            Scope::Select => !(i.ns == Ns::Html && matches!(t, T::Optgroup | T::Option)),
        }
    }

    /// "Has an element in scope" for a set of HTML tag names.
    fn in_scope_any(&self, targets: &[T], scope: Scope) -> bool {
        for &id in self.open.iter().rev() {
            if self.info[id].ns == Ns::Html && targets.contains(&self.tag(id)) {
                return true;
            }
            if self.scope_boundary(id, scope) {
                return false;
            }
        }
        false
    }

    fn in_scope(&self, t: T, scope: Scope) -> bool {
        self.in_scope_any(&[t], scope)
    }

    fn in_scope_node(&self, node: NodeId) -> bool {
        for &id in self.open.iter().rev() {
            if id == node {
                return true;
            }
            if self.scope_boundary(id, Scope::Default) {
                return false;
            }
        }
        false
    }

    fn has_open(&self, t: T) -> bool {
        self.open.iter().any(|&id| self.is(id, t))
    }

    fn pop(&mut self) -> NodeId {
        self.open.pop().expect("stack not empty")
    }

    /// Pop until an HTML element with one of these names has been popped.
    fn pop_until_any(&mut self, targets: &[T]) {
        while let Some(id) = self.open.pop() {
            if self.info[id].ns == Ns::Html && targets.contains(&self.tag(id)) {
                break;
            }
        }
    }

    fn pop_until(&mut self, t: T) {
        self.pop_until_any(&[t]);
    }

    fn pop_until_node(&mut self, node: NodeId) {
        while let Some(id) = self.open.pop() {
            if id == node {
                break;
            }
        }
    }

    fn remove_open(&mut self, node: NodeId) {
        if let Some(i) = self.open.iter().rposition(|&n| n == node) {
            self.open.remove(i);
        }
    }

    fn generate_implied_end_tags(&mut self, except: Option<T>) {
        while let Some(&c) = self.open.last() {
            let t = self.tag(c);
            if self.info[c].ns == Ns::Html
                && matches!(t, T::Dd | T::Dt | T::Li | T::Optgroup | T::Option | T::P | T::Rb | T::Rp | T::Rt | T::Rtc)
                && Some(t) != except
            {
                self.open.pop();
            } else {
                break;
            }
        }
    }

    fn generate_all_implied_end_tags(&mut self) {
        while let Some(&c) = self.open.last() {
            if self.info[c].ns == Ns::Html
                && matches!(
                    self.tag(c),
                    T::Caption
                        | T::Colgroup
                        | T::Dd
                        | T::Dt
                        | T::Li
                        | T::Optgroup
                        | T::Option
                        | T::P
                        | T::Rb
                        | T::Rp
                        | T::Rt
                        | T::Rtc
                        | T::Tbody
                        | T::Td
                        | T::Tfoot
                        | T::Th
                        | T::Thead
                        | T::Tr
                )
            {
                self.open.pop();
            } else {
                break;
            }
        }
    }

    /// The appropriate place for inserting a node.
    fn place(&self, override_target: Option<NodeId>) -> (NodeId, Option<NodeId>) {
        let target = override_target.unwrap_or_else(|| self.current());
        let (parent, before) = if self.foster
            && self.info[target].ns == Ns::Html
            && matches!(self.tag(target), T::Table | T::Tbody | T::Tfoot | T::Thead | T::Tr)
        {
            let last_template = self.open.iter().rposition(|&n| self.is(n, T::Template));
            let last_table = self.open.iter().rposition(|&n| self.is(n, T::Table));
            match (last_template, last_table) {
                (Some(tp), tb) if tb.is_none_or(|tb| tp > tb) => (self.open[tp], None),
                (_, None) => (self.open[0], None),
                (_, Some(tb)) => {
                    let table = self.open[tb];
                    match self.doc.parent(table) {
                        Some(p) => (p, Some(table)),
                        None => (self.open[tb - 1], None),
                    }
                }
            }
        } else {
            (target, None)
        };
        if self.is(parent, T::Template) { (self.template_contents(parent), None) } else { (parent, before) }
    }

    /// The place for a new element: the appropriate place, except that inside an element
    /// [`MAXIMUM_DEPTH`] deep or deeper it goes at the end of that element's ancestor one less
    /// deep ([`Builder::capped`]). An element fostered before a table is not capped. Text and
    /// comments still go inside. With the place, how deep the new element is there: 0 (unknown)
    /// before a table.
    #[inline]
    fn element_place(&mut self) -> ((NodeId, Option<NodeId>), usize) {
        let current = self.current();
        if !self.foster
            && !self.is(current, T::Template)
            && let Some(depth) = self.known_depth(current)
            && depth < MAXIMUM_DEPTH
        {
            self.deepest = self.deepest.max(depth + 1);
            return ((current, None), depth + 1);
        }
        self.capped_place()
    }

    /// [`Builder::element_place`] in every case.
    #[inline(never)]
    fn capped_place(&mut self) -> ((NodeId, Option<NodeId>), usize) {
        let (parent, before) = self.place(None);
        if before.is_some() {
            return ((parent, before), 0);
        }
        let current = self.current();
        let host = if parent == current || self.is(current, T::Template) {
            current
        } else {
            self.template_host(parent).unwrap_or(parent)
        };
        let (target, depth) = self.capped(host);
        self.deepest = self.deepest.max(depth + 1);
        let at = if target == host { (parent, None) } else { self.contents_or(target) };
        (at, depth + 1)
    }

    /// Push an element just inserted on the stack of open elements, `depth` deep (0 unknown).
    fn push_open(&mut self, id: NodeId, depth: usize) {
        self.know_depth(id, depth);
        self.open.push(id);
    }

    /// Where an element meant for `target` goes and how deep that is: `target` itself, or once
    /// `target` is [`MAXIMUM_DEPTH`] deep or deeper, its ancestor one less deep (a template's
    /// contents counting as its children). Prowlarr 3.1 (AngleSharp 1.10.5's `MaximumDepth`) does
    /// so for every element it inserts from a token, a reconstructed formatting element included,
    /// while still pushing it on the stack of open elements and the list of active formatting
    /// elements (`rig/defs/dredgrprobenest.yml`); browsers limit nesting the same way.
    fn capped(&mut self, target: NodeId) -> (NodeId, usize) {
        let mut depth = self.depth(target);
        let mut node = target;
        while depth >= MAXIMUM_DEPTH
            && let Some(parent) = self.element_parent(node)
        {
            node = parent;
            depth -= 1;
        }
        (node, depth)
    }

    /// How deep `id` is if that is known since the last move.
    #[inline]
    fn known_depth(&self, id: NodeId) -> Option<usize> {
        let info = self.info[id];
        (info.depth != 0 && info.moves == self.moves).then_some(info.depth as usize)
    }

    /// How deep an element is: `html` 1 deep, a template's contents its children, an element out
    /// of the tree 1 deep. Known from the element or its nearest ancestor whose depth is known
    /// since the last move, and then kept on the element.
    fn depth(&mut self, id: NodeId) -> usize {
        let mut above = 0;
        let mut node = id;
        let depth = loop {
            if let Some(depth) = self.known_depth(node) {
                break depth + above;
            }
            match self.element_parent(node) {
                Some(parent) => {
                    above += 1;
                    node = parent;
                }
                None => break 1 + above,
            }
        };
        self.know_depth(id, depth);
        depth
    }

    /// Keep how deep `id` is now; past `u16::MAX`, unknown.
    fn know_depth(&mut self, id: NodeId, depth: usize) {
        let info = &mut self.info[id];
        info.depth = u16::try_from(depth).unwrap_or(0);
        info.moves = self.moves;
    }

    /// Count a move of elements in the tree. Every known depth is forgotten when the count wraps,
    /// so that none is taken for current.
    fn moved(&mut self) {
        self.moves = self.moves.wrapping_add(1);
        if self.moves == 0 {
            for info in &mut self.info {
                info.depth = 0;
            }
        }
    }

    /// An element's parent element, the template for a child of a template's contents.
    fn element_parent(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.doc.parent(id)?;
        match self.template_host(parent) {
            Some(template) => Some(template),
            None => self.doc.is_element(parent).then_some(parent),
        }
    }

    /// The template whose contents `id` is.
    fn template_host(&self, id: NodeId) -> Option<NodeId> {
        if !matches!(self.doc.kind(id), Kind::Fragment) {
            return None;
        }
        self.templates.iter().find(|&&(_, c)| c == id).map(|&(t, _)| t)
    }

    /// Lift what the adoption agency moved deeper than [`MAXIMUM_DEPTH`]: the element children of
    /// an element that deep (a template's own, then its contents') move, in order, to right after
    /// it, where they are that deep in turn; text and comments stay. Prowlarr 3.1 (AngleSharp
    /// 1.10.5's `MaximumDepth`) repairs the tree so when a parse ends, while the adoption agency
    /// itself moves elements without a limit (`rig/defs/dredgrprobenest.yml`, mode g506).
    fn limit_depth(&mut self) {
        let mut todo: Vec<(NodeId, usize)> = self.doc.first_child(DOCUMENT).map(|c| (c, 1)).into_iter().collect();
        while let Some((node, depth)) = todo.pop() {
            let element = self.doc.is_element(node);
            if element && depth >= MAXIMUM_DEPTH {
                let contents = self.is(node, T::Template).then(|| self.template_contents(node));
                let lifted: Vec<NodeId> = self
                    .doc
                    .children(node)
                    .chain(contents.into_iter().flat_map(|c| self.doc.children(c)))
                    .filter(|&c| self.doc.is_element(c))
                    .collect();
                let parent = self.doc.parent(node).expect("an element that deep has a parent");
                let mut after = node;
                for child in lifted {
                    let before = self.doc.next_sibling(after);
                    self.doc.link_before(parent, child, before);
                    after = child;
                }
            }
            if let Some(next) = self.doc.next_sibling(node) {
                todo.push((next, depth));
            }
            if element && depth < MAXIMUM_DEPTH {
                if let Some(first) = self.doc.first_child(node) {
                    todo.push((first, depth + 1));
                }
                if self.is(node, T::Template)
                    && let Some(first) = self.doc.first_child(self.template_contents(node))
                {
                    todo.push((first, depth + 1));
                }
            }
        }
    }

    /// The end of `id`, or of its contents for a template.
    fn contents_or(&self, id: NodeId) -> (NodeId, Option<NodeId>) {
        if self.is(id, T::Template) { (self.template_contents(id), None) } else { (id, None) }
    }

    fn insert_element(&mut self, t: &StartTag<'_>, ns: Ns) -> NodeId {
        let (at, depth) = self.element_place();
        let id = self.create_element_at(t, ns, Some(at));
        self.push_open(id, depth);
        id
    }

    fn insert_html(&mut self, t: &StartTag<'_>) -> NodeId {
        self.insert_element(t, Ns::Html)
    }

    fn insert_bare(&mut self, tag: T) -> NodeId {
        self.insert_html(&StartTag::bare(tag))
    }

    fn insert_comment(&mut self, text: &str, at: Option<(NodeId, Option<NodeId>)>) {
        let at = at.unwrap_or_else(|| self.place(None));
        let span = self.doc.push_str(text);
        let id = self.create(NodeData::Comment(span), Info::default());
        self.insert_at(at, id);
    }

    fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let (parent, before) = self.place(None);
        if parent == DOCUMENT {
            return;
        }
        let prev = match before {
            Some(b) => self.doc.prev_sibling(b),
            None => self.doc.last_child(parent),
        };
        if let Some(p) = prev
            && let NodeData::Text(span) = self.doc.nodes[p].data
        {
            let merged = if span.end() == self.doc.strings.len() {
                self.doc.strings.push_str(text);
                Span { start: span.start, len: span.len + text.len() as u32 }
            } else {
                let start = self.doc.strings.len() as u32;
                self.doc.strings.extend_from_within(span.range());
                self.doc.strings.push_str(text);
                Span { start, len: span.len + text.len() as u32 }
            };
            self.doc.nodes[p].data = NodeData::Text(merged);
            return;
        }
        let span = self.doc.push_str(text);
        self.create_at(NodeData::Text(span), Info::default(), Some((parent, before)));
    }

    fn add_missing_attrs(&mut self, id: NodeId, t: &StartTag<'_>) {
        let NodeData::Element { attrs: (mut first, mut count), .. } = self.doc.nodes[id].data else { return };
        let (from, added) = t.attrs;
        for i in from as usize..(from + added) as usize {
            let pair = self.doc.attrs[i];
            if self.doc.attrs(id).any(|(have, _)| have == self.doc.str(pair[0])) {
                continue;
            }
            if (first + count) as usize != self.doc.attrs.len() {
                let at = self.doc.attrs.len() as u32;
                self.doc.attrs.extend_from_within(first as usize..(first + count) as usize);
                first = at;
            }
            self.doc.attrs.push(pair);
            count += 1;
            if let NodeData::Element { attrs, .. } = &mut self.doc.nodes[id].data {
                *attrs = (first, count);
            }
        }
    }

    /// Remove the attributes `(first, count)` of a start tag no element took (an ignored tag, or
    /// `<html>` or `<body>` copying them onto an open element), when nothing was written to the
    /// attribute table after them (their text: when nothing was written after `text_end`).
    fn drop_untaken_attrs(&mut self, first: u32, count: u32, text_end: usize) {
        if count > 0 && self.doc.attrs.len() == (first + count) as usize {
            if self.doc.strings.len() == text_end {
                self.doc.strings.truncate(self.doc.attrs[first as usize][0].start as usize);
            }
            self.doc.attrs.truncate(first as usize);
        }
    }

    /// Whether two elements have the same attributes (in any order).
    fn same_attrs(&self, a: NodeId, b: NodeId) -> bool {
        self.doc.attrs(a).count() == self.doc.attrs(b).count()
            && self.doc.attrs(a).all(|x| self.doc.attrs(b).any(|y| x == y))
    }

    fn push_formatting(&mut self, id: NodeId) {
        // Noah's Ark: at most three equal entries after the last marker.
        let (mut same, mut earliest) = (0, 0);
        for (i, e) in self.active.iter().enumerate().rev() {
            match *e {
                Formatting::Marker => break,
                Formatting::Element(_, src) => {
                    if self.info[src].ns == self.info[id].ns && self.doc.same_name(src, id) && self.same_attrs(src, id)
                    {
                        same += 1;
                        earliest = i;
                    }
                }
            }
        }
        if same >= 3 {
            self.active.remove(earliest);
        }
        self.active.push(Formatting::Element(id, id));
    }

    fn active_index(&self, node: NodeId) -> Option<usize> {
        self.active.iter().rposition(|e| matches!(e, Formatting::Element(n, _) if *n == node))
    }

    /// Whether a node is on the stack of open elements.
    fn is_open(&self, node: NodeId) -> bool {
        self.open.iter().rev().any(|&n| n == node)
    }

    fn reconstruct_formatting(&mut self) {
        let Some(last) = self.active.last() else { return };
        match last {
            Formatting::Marker => return,
            Formatting::Element(n, _) if self.is_open(*n) => return,
            _ => {}
        }
        let mut i = self.active.len() - 1;
        while i > 0 {
            match &self.active[i - 1] {
                Formatting::Marker => break,
                Formatting::Element(n, _) if self.is_open(*n) => break,
                _ => i -= 1,
            }
        }
        for k in i..self.active.len() {
            let Formatting::Element(_, src) = self.active[k] else { continue };
            let (at, depth) = self.element_place();
            let id = self.clone_element(src);
            self.insert_at(at, id);
            self.push_open(id, depth);
            self.active[k] = Formatting::Element(id, src);
        }
    }

    fn clear_formatting_to_marker(&mut self) {
        while let Some(e) = self.active.pop() {
            if matches!(e, Formatting::Marker) {
                break;
            }
        }
    }

    /// The adoption agency algorithm. Returns `false` when the token must be handled as "any
    /// other end tag".
    fn adoption_agency(&mut self, subject: T, name: &str) -> bool {
        let cur = self.current();
        if self.matches_end(cur, subject, name) {
            if matches!(self.active.last(), Some(&Formatting::Element(n, _)) if n == cur) {
                self.open.pop();
                self.active.pop();
                return true;
            }
            if self.active_index(cur).is_none() {
                self.pop();
                return true;
            }
        }
        for _ in 0..8 {
            let mut fe_index = None;
            for (i, e) in self.active.iter().enumerate().rev() {
                match e {
                    Formatting::Marker => break,
                    Formatting::Element(_, src) if self.matches_end(*src, subject, name) => {
                        fe_index = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let Some(fe_index) = fe_index else { return false };
            let Formatting::Element(fe, fe_src) = self.active[fe_index] else { unreachable!() };
            let Some(fe_stack) = self.open.iter().rposition(|&n| n == fe) else {
                self.active.remove(fe_index);
                return true;
            };
            if !self.in_scope_node(fe) {
                return true;
            }
            let furthest = (fe_stack + 1..self.open.len()).find(|&i| self.special(self.open[i]));
            let Some(fb_stack) = furthest else {
                self.open.truncate(fe_stack);
                self.active.remove(fe_index);
                return true;
            };
            let furthest_block = self.open[fb_stack];
            let common_ancestor = self.open[fe_stack - 1];
            let mut bookmark = fe_index;
            let mut node_stack = fb_stack;
            let mut last_node = furthest_block;
            let mut inner = 0;
            loop {
                inner += 1;
                node_stack -= 1;
                let node = self.open[node_stack];
                if node == fe {
                    break;
                }
                let mut node_active = self.active_index(node);
                if inner > 3
                    && let Some(i) = node_active
                {
                    self.active.remove(i);
                    if i < bookmark {
                        bookmark -= 1;
                    }
                    node_active = None;
                }
                let Some(ai) = node_active else {
                    self.open.remove(node_stack);
                    continue;
                };
                let Formatting::Element(_, src) = self.active[ai] else { unreachable!() };
                let new = self.clone_element(src);
                self.active[ai] = Formatting::Element(new, src);
                self.open[node_stack] = new;
                if last_node == furthest_block {
                    bookmark = ai + 1;
                }
                self.append(new, last_node);
                last_node = new;
            }
            let was = self.depth(furthest_block);
            let at = self.place(Some(common_ancestor));
            self.insert_at(at, last_node);
            let new = self.clone_element(fe_src);
            self.doc.move_children(furthest_block, new);
            self.append(furthest_block, new);
            self.moved();
            let now = self.depth(furthest_block);
            self.deepest = (self.deepest + (now + 1).saturating_sub(was)).max(now + 1);
            let fe_now = self.active_index(fe).expect("formatting element still listed");
            self.active.remove(fe_now);
            if fe_now < bookmark {
                bookmark -= 1;
            }
            self.active.insert(bookmark.min(self.active.len()), Formatting::Element(new, fe_src));
            self.remove_open(fe);
            let fb_now = self.open.iter().rposition(|&n| n == furthest_block).expect("furthest block open");
            self.open.insert(fb_now + 1, new);
        }
        true
    }

    fn close_p(&mut self) {
        self.generate_implied_end_tags(Some(T::P));
        self.pop_until(T::P);
    }

    fn close_p_in_button_scope(&mut self) {
        if self.in_scope(T::P, Scope::Button) {
            self.close_p();
        }
    }

    fn reset_mode(&mut self) {
        let mut i = self.open.len();
        while i > 0 {
            i -= 1;
            let node = self.open[i];
            let last = i == 0;
            if self.info[node].ns != Ns::Html {
                if last {
                    self.mode = Mode::InBody;
                    return;
                }
                continue;
            }
            match self.tag(node) {
                T::Select if !last => {
                    for k in (0..i).rev() {
                        let a = self.open[k];
                        if self.is(a, T::Template) {
                            break;
                        }
                        if self.is(a, T::Table) {
                            self.mode = Mode::InSelectInTable;
                            return;
                        }
                    }
                    self.mode = Mode::InSelect;
                    return;
                }
                T::Td | T::Th if !last => {
                    self.mode = Mode::InCell;
                    return;
                }
                T::Tr => {
                    self.mode = Mode::InRow;
                    return;
                }
                T::Tbody | T::Thead | T::Tfoot => {
                    self.mode = Mode::InTableBody;
                    return;
                }
                T::Caption => {
                    self.mode = Mode::InCaption;
                    return;
                }
                T::Colgroup => {
                    self.mode = Mode::InColumnGroup;
                    return;
                }
                T::Table => {
                    self.mode = Mode::InTable;
                    return;
                }
                T::Template => {
                    self.mode = *self.template_modes.last().unwrap_or(&Mode::InBody);
                    return;
                }
                T::Head if !last => {
                    self.mode = Mode::InHead;
                    return;
                }
                T::Body => {
                    self.mode = Mode::InBody;
                    return;
                }
                T::Frameset => {
                    self.mode = Mode::InFrameset;
                    return;
                }
                T::Html => {
                    self.mode = if self.head.is_none() { Mode::BeforeHead } else { Mode::AfterHead };
                    return;
                }
                _ if last => {
                    self.mode = Mode::InBody;
                    return;
                }
                _ => {}
            }
        }
        self.mode = Mode::InBody;
    }

    fn raw_text(&mut self, t: &StartTag<'_>, state: State) {
        self.insert_html(t);
        self.switch_to = Some(state);
        self.original = self.mode;
        self.mode = Mode::Text;
    }

    fn clear_to_table_context(&mut self, stops: &[T]) {
        while let Some(&c) = self.open.last() {
            if self.info[c].ns == Ns::Html
                && (stops.contains(&self.tag(c)) || matches!(self.tag(c), T::Template | T::Html))
            {
                break;
            }
            self.open.pop();
        }
    }

    /// Whether a token goes to the insertion mode (not to the rules for foreign content).
    fn html_content(&self, start: Option<&StartTag<'_>>, text: bool) -> bool {
        let Some(&cur) = self.open.last() else { return true };
        let i = self.info[cur];
        if i.ns == Ns::Html {
            return true;
        }
        if self.mathml_text_ip(cur) && (text || start.is_some_and(|s| !matches!(s.tag, T::Mglyph | T::Malignmark))) {
            return true;
        }
        if i.ns == Ns::MathMl && self.tag(cur) == T::AnnotationXml && start.is_some_and(|s| s.tag == T::Svg) {
            return true;
        }
        self.html_ip(cur) && (text || start.is_some())
    }

    fn dispatch(&mut self, tok: &Tok<'_>) {
        if self.ignore_lf {
            self.ignore_lf = false;
        }
        if self.mode == Mode::InTableText {
            self.flush_table_text();
        }
        // A loop per kind of token, so that each reads of the token only what its kind wrote.
        // In one shared loop LLVM hoists the reads of a start tag's fields above the kind check;
        // for an end tag they overlap its narrower stores just made, which x86-64 cannot forward
        // to the wider loads: a stall of about 20 cycles per token.
        match tok {
            Tok::Start(s) => while self.handle(tok, self.html_content(Some(s), false)) == Again {},
            Tok::Eof => while self.handle(tok, true) == Again {},
            _ => while self.handle(tok, self.html_content(None, false)) == Again {},
        }
    }

    /// A token by the current insertion mode (`html`) or by the rules for foreign content.
    #[inline(always)]
    fn handle(&mut self, tok: &Tok<'_>, html: bool) -> Flow {
        if html { self.step(self.mode, tok) } else { self.foreign(tok) }
    }

    fn dispatch_text(&mut self, mut s: &str) {
        if self.ignore_lf {
            self.ignore_lf = false;
            if let Some(rest) = s.strip_prefix('\n') {
                s = rest;
            }
        }
        while !s.is_empty() {
            let n = if self.html_content(None, true) { self.text(self.mode, s) } else { self.foreign_text(s) };
            s = &s[n..];
        }
    }

    /// Handle a run of characters in a mode; returns how many bytes were consumed (fewer than
    /// all when the mode changed and the rest must be reprocessed).
    fn text(&mut self, mode: Mode, s: &str) -> usize {
        match mode {
            Mode::Initial | Mode::BeforeHtml | Mode::BeforeHead => {
                let n = ws_prefix(s);
                if n > 0 {
                    return n;
                }
                self.anything_else(mode);
                0
            }
            Mode::InHead | Mode::InHeadNoscript | Mode::AfterHead => {
                let n = ws_prefix(s);
                if n > 0 {
                    self.insert_text(&s[..n]);
                    return n;
                }
                if mode == Mode::InHeadNoscript {
                    self.pop();
                    self.mode = Mode::InHead;
                } else {
                    self.anything_else(mode);
                }
                0
            }
            Mode::InBody | Mode::InCaption | Mode::InCell | Mode::InTemplate => self.body_text(s),
            Mode::Text => {
                self.insert_text(s);
                s.len()
            }
            Mode::InTable | Mode::InTableBody | Mode::InRow => {
                let cur = self.current();
                if self.info[cur].ns == Ns::Html
                    && matches!(self.tag(cur), T::Table | T::Tbody | T::Template | T::Tfoot | T::Thead | T::Tr)
                {
                    self.table_text.clear();
                    self.table_text_dirty = false;
                    self.original = self.mode;
                    self.mode = Mode::InTableText;
                    self.text(Mode::InTableText, s)
                } else {
                    self.foster = true;
                    let n = self.body_text(s);
                    self.foster = false;
                    n
                }
            }
            Mode::InTableText => {
                for part in s.split('\0') {
                    if !is_ws_str(part) {
                        self.table_text_dirty = true;
                    }
                    self.table_text.push_str(part);
                }
                s.len()
            }
            Mode::InColumnGroup => {
                let n = ws_prefix(s);
                if n > 0 {
                    self.insert_text(&s[..n]);
                    return n;
                }
                if !self.current_is(T::Colgroup) {
                    return s.chars().next().map_or(1, char::len_utf8);
                }
                self.pop();
                self.mode = Mode::InTable;
                0
            }
            Mode::InSelect | Mode::InSelectInTable => {
                for part in s.split('\0') {
                    self.insert_text(part);
                }
                s.len()
            }
            Mode::AfterBody | Mode::AfterAfterBody => {
                let n = ws_prefix(s);
                if n > 0 {
                    self.body_text(&s[..n]);
                    return n;
                }
                self.mode = Mode::InBody;
                0
            }
            Mode::InFrameset | Mode::AfterFrameset => {
                let ws: String = s.chars().filter(|c| matches!(c, '\t' | '\n' | '\x0C' | ' ')).collect();
                self.insert_text(&ws);
                s.len()
            }
            Mode::AfterAfterFrameset => {
                let ws: String = s.chars().filter(|c| matches!(c, '\t' | '\n' | '\x0C' | ' ')).collect();
                self.body_text(&ws);
                s.len()
            }
        }
    }

    fn body_text(&mut self, s: &str) -> usize {
        let b = s.as_bytes();
        let nul = if b.len() <= 16 { b.contains(&0) } else { memchr::memchr(0, b).is_some() };
        if nul {
            for part in s.split('\0') {
                self.body_text_plain(part);
            }
        } else {
            self.body_text_plain(s);
        }
        s.len()
    }

    fn body_text_plain(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.reconstruct_formatting();
        self.insert_text(s);
        if self.frameset_ok && !is_ws_str(s) {
            self.frameset_ok = false;
        }
    }

    fn foreign_text(&mut self, s: &str) -> usize {
        let text = s.replace('\0', "\u{FFFD}");
        self.insert_text(&text);
        if self.frameset_ok && s.bytes().any(|b| !matches!(b, b'\t' | b'\n' | b'\x0C' | b' ' | 0)) {
            self.frameset_ok = false;
        }
        s.len()
    }

    /// The "anything else" branch of the first modes, shared by text and tags.
    fn anything_else(&mut self, mode: Mode) {
        match mode {
            Mode::Initial => {
                self.quirks = Quirks::Full;
                self.mode = Mode::BeforeHtml;
            }
            Mode::BeforeHtml => {
                let id = self.create_element(&StartTag::bare(T::Html), Ns::Html);
                self.append(DOCUMENT, id);
                self.open.push(id);
                self.mode = Mode::BeforeHead;
            }
            Mode::BeforeHead => {
                let id = self.insert_bare(T::Head);
                self.head = Some(id);
                self.mode = Mode::InHead;
            }
            Mode::InHead => {
                self.pop();
                self.mode = Mode::AfterHead;
            }
            Mode::AfterHead => {
                self.insert_bare(T::Body);
                self.mode = Mode::InBody;
            }
            _ => unreachable!("no shared anything-else for {mode:?}"),
        }
    }

    fn step(&mut self, mode: Mode, tok: &Tok<'_>) -> Flow {
        match mode {
            Mode::Initial => self.initial(tok),
            Mode::BeforeHtml => self.before_html(tok),
            Mode::BeforeHead => self.before_head(tok),
            Mode::InHead => self.in_head(tok),
            Mode::InHeadNoscript => self.in_head_noscript(tok),
            Mode::AfterHead => self.after_head(tok),
            Mode::InBody => self.in_body(tok),
            Mode::Text => self.in_text(tok),
            Mode::InTable => self.in_table(tok),
            Mode::InTableText => self.in_table_text(tok),
            Mode::InCaption => self.in_caption(tok),
            Mode::InColumnGroup => self.in_column_group(tok),
            Mode::InTableBody => self.in_table_body(tok),
            Mode::InRow => self.in_row(tok),
            Mode::InCell => self.in_cell(tok),
            Mode::InSelect => self.in_select(tok),
            Mode::InSelectInTable => self.in_select_in_table(tok),
            Mode::InTemplate => self.in_template(tok),
            Mode::AfterBody => self.after_body(tok),
            Mode::InFrameset => self.in_frameset(tok),
            Mode::AfterFrameset => self.after_frameset(tok),
            Mode::AfterAfterBody => self.after_after_body(tok),
            Mode::AfterAfterFrameset => self.after_after_frameset(tok),
        }
    }

    fn initial(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, Some((DOCUMENT, None)));
                Done
            }
            Tok::Doctype(d) => {
                self.doc.doctypes.push([
                    d.name.clone().unwrap_or_default(),
                    d.public_id.clone().unwrap_or_default(),
                    d.system_id.clone().unwrap_or_default(),
                ]);
                let id = self.create(NodeData::Doctype(self.doc.doctypes.len() as u32 - 1), Info::default());
                self.append(DOCUMENT, id);
                self.quirks = quirks_of(d);
                self.mode = Mode::BeforeHtml;
                Done
            }
            _ => {
                self.anything_else(Mode::Initial);
                Again
            }
        }
    }

    fn before_html(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Doctype(_) => Done,
            Tok::Comment(c) => {
                self.insert_comment(c, Some((DOCUMENT, None)));
                Done
            }
            Tok::Start(t) if t.tag == T::Html => {
                let id = self.create_element(t, Ns::Html);
                self.append(DOCUMENT, id);
                self.open.push(id);
                self.mode = Mode::BeforeHead;
                Done
            }
            Tok::End(t, _) if !matches!(t, T::Head | T::Body | T::Html | T::Br) => Done,
            _ => {
                self.anything_else(Mode::BeforeHtml);
                Again
            }
        }
    }

    fn before_head(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::Start(t) if t.tag == T::Head => {
                let id = self.insert_html(t);
                self.head = Some(id);
                self.mode = Mode::InHead;
                Done
            }
            Tok::End(t, _) if !matches!(t, T::Head | T::Body | T::Html | T::Br) => Done,
            _ => {
                self.anything_else(Mode::BeforeHead);
                Again
            }
        }
    }

    fn in_head(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => match t.tag {
                T::Html => self.in_body(tok),
                T::Base | T::Basefont | T::Bgsound | T::Link | T::Meta => {
                    self.insert_html(t);
                    self.pop();
                    Done
                }
                T::Title => {
                    self.raw_text(t, State::Rcdata);
                    Done
                }
                T::Noscript if self.scripting => {
                    self.raw_text(t, State::Rawtext);
                    Done
                }
                T::Noframes | T::Style => {
                    self.raw_text(t, State::Rawtext);
                    Done
                }
                T::Noscript => {
                    self.insert_html(t);
                    self.mode = Mode::InHeadNoscript;
                    Done
                }
                T::Script => {
                    self.raw_text(t, State::ScriptData);
                    Done
                }
                T::Template => {
                    if let Some(host) = self.declarative_shadow_host(t) {
                        self.shadow_hosts.push(host);
                        let id = self.create_element(t, Ns::Html);
                        self.open.push(id);
                    } else {
                        self.insert_html(t);
                    }
                    self.active.push(Formatting::Marker);
                    self.frameset_ok = false;
                    self.mode = Mode::InTemplate;
                    self.template_modes.push(Mode::InTemplate);
                    Done
                }
                T::Head => Done,
                _ => {
                    self.anything_else(Mode::InHead);
                    Again
                }
            },
            Tok::End(t, _) => match t {
                T::Head => {
                    self.pop();
                    self.mode = Mode::AfterHead;
                    Done
                }
                T::Body | T::Html | T::Br => {
                    self.anything_else(Mode::InHead);
                    Again
                }
                T::Template => {
                    if self.has_open(T::Template) {
                        self.generate_all_implied_end_tags();
                        self.pop_until(T::Template);
                        self.clear_formatting_to_marker();
                        self.template_modes.pop();
                        self.reset_mode();
                    }
                    Done
                }
                _ => Done,
            },
            Tok::Eof => {
                self.anything_else(Mode::InHead);
                Again
            }
        }
    }

    fn in_head_noscript(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Doctype(_) => Done,
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::End(T::Noscript, _) => {
                self.pop();
                self.mode = Mode::InHead;
                Done
            }
            Tok::Comment(_) => self.in_head(tok),
            Tok::Start(t) if matches!(t.tag, T::Basefont | T::Bgsound | T::Link | T::Meta | T::Noframes | T::Style) => {
                self.in_head(tok)
            }
            Tok::Start(t) if matches!(t.tag, T::Head | T::Noscript) => Done,
            Tok::End(t, _) if *t != T::Br => Done,
            _ => {
                self.pop();
                self.mode = Mode::InHead;
                Again
            }
        }
    }

    fn after_head(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => match t.tag {
                T::Html => self.in_body(tok),
                T::Body => {
                    self.insert_html(t);
                    self.frameset_ok = false;
                    self.mode = Mode::InBody;
                    Done
                }
                T::Frameset => {
                    self.insert_html(t);
                    self.mode = Mode::InFrameset;
                    Done
                }
                T::Base
                | T::Basefont
                | T::Bgsound
                | T::Link
                | T::Meta
                | T::Noframes
                | T::Script
                | T::Style
                | T::Template
                | T::Title => {
                    let head = self.head.expect("head exists after head");
                    self.open.push(head);
                    let flow = self.in_head(tok);
                    self.remove_open(head);
                    flow
                }
                T::Head => Done,
                _ => {
                    self.anything_else(Mode::AfterHead);
                    Again
                }
            },
            Tok::End(T::Template, _) => self.in_head(tok),
            Tok::End(t, _) if !matches!(t, T::Body | T::Html | T::Br) => Done,
            _ => {
                self.anything_else(Mode::AfterHead);
                Again
            }
        }
    }

    fn in_body(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => self.body_start(t),
            Tok::End(t, name) => self.body_end(*t, name),
            Tok::Eof => {
                if !self.template_modes.is_empty() {
                    return self.in_template(tok);
                }
                Done
            }
        }
    }

    fn body_start(&mut self, t: &StartTag<'_>) -> Flow {
        match t.tag {
            T::Html => {
                if !self.has_open(T::Template) {
                    let html = self.open[0];
                    self.add_missing_attrs(html, t);
                }
            }
            T::Base
            | T::Basefont
            | T::Bgsound
            | T::Link
            | T::Meta
            | T::Noframes
            | T::Script
            | T::Style
            | T::Template
            | T::Title => {
                return self.in_head(&Tok::Start(*t));
            }
            T::Body => {
                if self.open.len() > 1 && self.is(self.open[1], T::Body) && !self.has_open(T::Template) {
                    self.frameset_ok = false;
                    let body = self.open[1];
                    self.add_missing_attrs(body, t);
                }
            }
            T::Frameset => {
                if self.open.len() > 1 && self.is(self.open[1], T::Body) && self.frameset_ok {
                    let body = self.open[1];
                    self.detach(body);
                    self.open.truncate(1);
                    self.insert_html(t);
                    self.mode = Mode::InFrameset;
                }
            }
            T::Address
            | T::Article
            | T::Aside
            | T::Blockquote
            | T::Center
            | T::Details
            | T::Dialog
            | T::Dir
            | T::Div
            | T::Dl
            | T::Fieldset
            | T::Figcaption
            | T::Figure
            | T::Footer
            | T::Header
            | T::Hgroup
            | T::Main
            | T::Menu
            | T::Nav
            | T::Ol
            | T::P
            | T::Search
            | T::Section
            | T::Summary
            | T::Ul => {
                self.close_p_in_button_scope();
                self.insert_html(t);
            }
            T::H1 | T::H2 | T::H3 | T::H4 | T::H5 | T::H6 => {
                self.close_p_in_button_scope();
                if self.open.last().is_some_and(|&c| {
                    self.info[c].ns == Ns::Html && matches!(self.tag(c), T::H1 | T::H2 | T::H3 | T::H4 | T::H5 | T::H6)
                }) {
                    self.pop();
                }
                self.insert_html(t);
            }
            T::Pre | T::Listing => {
                self.close_p_in_button_scope();
                self.insert_html(t);
                self.ignore_lf = true;
                self.frameset_ok = false;
            }
            T::Form => {
                let template = self.has_open(T::Template);
                if self.form.is_none() || template {
                    self.close_p_in_button_scope();
                    let id = self.insert_html(t);
                    if !template {
                        self.form = Some(id);
                    }
                }
            }
            T::Li | T::Dd | T::Dt => {
                self.frameset_ok = false;
                let targets: &[T] = if t.tag == T::Li { &[T::Li] } else { &[T::Dd, T::Dt] };
                for i in (0..self.open.len()).rev() {
                    let node = self.open[i];
                    if self.info[node].ns == Ns::Html && targets.contains(&self.tag(node)) {
                        let nt = self.tag(node);
                        self.generate_implied_end_tags(Some(nt));
                        self.pop_until(nt);
                        break;
                    }
                    if self.special(node)
                        && !(self.info[node].ns == Ns::Html && matches!(self.tag(node), T::Address | T::Div | T::P))
                    {
                        break;
                    }
                }
                self.close_p_in_button_scope();
                self.insert_html(t);
            }
            T::Plaintext => {
                self.close_p_in_button_scope();
                self.insert_html(t);
                self.switch_to = Some(State::Plaintext);
            }
            T::Button => {
                if self.in_scope(T::Button, Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(T::Button);
                }
                self.reconstruct_formatting();
                self.insert_html(t);
                self.frameset_ok = false;
            }
            T::A => {
                let mut existing = None;
                for e in self.active.iter().rev() {
                    match e {
                        Formatting::Marker => break,
                        Formatting::Element(n, src) if self.is(*src, T::A) => {
                            existing = Some(*n);
                            break;
                        }
                        _ => {}
                    }
                }
                if let Some(a) = existing {
                    if !self.adoption_agency(T::A, "a") {
                        self.any_other_end(T::A, "a");
                    }
                    if let Some(i) = self.active_index(a) {
                        self.active.remove(i);
                    }
                    self.remove_open(a);
                }
                self.reconstruct_formatting();
                let id = self.insert_html(t);
                self.push_formatting(id);
            }
            T::B
            | T::Big
            | T::Code
            | T::Em
            | T::Font
            | T::I
            | T::S
            | T::Small
            | T::Strike
            | T::Strong
            | T::Tt
            | T::U => {
                self.reconstruct_formatting();
                let id = self.insert_html(t);
                self.push_formatting(id);
            }
            T::Nobr => {
                self.reconstruct_formatting();
                if self.in_scope(T::Nobr, Scope::Default) {
                    if !self.adoption_agency(T::Nobr, "nobr") {
                        self.any_other_end(T::Nobr, "nobr");
                    }
                    self.reconstruct_formatting();
                }
                let id = self.insert_html(t);
                self.push_formatting(id);
            }
            T::Applet | T::Marquee | T::Object => {
                self.reconstruct_formatting();
                self.insert_html(t);
                self.active.push(Formatting::Marker);
                self.frameset_ok = false;
            }
            T::Table => {
                if self.quirks != Quirks::Full {
                    self.close_p_in_button_scope();
                }
                self.insert_html(t);
                self.frameset_ok = false;
                self.mode = Mode::InTable;
            }
            T::Area | T::Br | T::Embed | T::Img | T::Keygen | T::Wbr => {
                self.reconstruct_formatting();
                self.insert_html(t);
                self.pop();
                self.frameset_ok = false;
            }
            T::Input => {
                let hidden = self.attr_is(t, "type", "hidden");
                self.reconstruct_formatting();
                self.insert_html(t);
                self.pop();
                if !hidden {
                    self.frameset_ok = false;
                }
            }
            T::Param | T::Source | T::Track => {
                self.insert_html(t);
                self.pop();
            }
            T::Hr => {
                self.close_p_in_button_scope();
                self.insert_html(t);
                self.pop();
                self.frameset_ok = false;
            }
            T::Image => {
                let mut img = *t;
                img.tag = T::Img;
                img.name = "img";
                return self.body_start(&img);
            }
            T::Textarea => {
                self.insert_html(t);
                self.ignore_lf = true;
                self.switch_to = Some(State::Rcdata);
                self.original = self.mode;
                self.frameset_ok = false;
                self.mode = Mode::Text;
            }
            T::Xmp => {
                self.close_p_in_button_scope();
                self.reconstruct_formatting();
                self.frameset_ok = false;
                self.raw_text(t, State::Rawtext);
            }
            T::Iframe => {
                self.frameset_ok = false;
                self.raw_text(t, State::Rawtext);
            }
            T::Noembed => self.raw_text(t, State::Rawtext),
            T::Noscript if self.scripting => self.raw_text(t, State::Rawtext),
            T::Select => {
                self.reconstruct_formatting();
                self.insert_html(t);
                self.frameset_ok = false;
                self.mode = if matches!(
                    self.mode,
                    Mode::InTable | Mode::InCaption | Mode::InTableBody | Mode::InRow | Mode::InCell
                ) {
                    Mode::InSelectInTable
                } else {
                    Mode::InSelect
                };
            }
            T::Optgroup | T::Option => {
                if self.current_is(T::Option) {
                    self.pop();
                }
                self.reconstruct_formatting();
                self.insert_html(t);
            }
            T::Rb | T::Rtc => {
                if self.in_scope(T::Ruby, Scope::Default) {
                    self.generate_implied_end_tags(None);
                }
                self.insert_html(t);
            }
            T::Rp | T::Rt => {
                if self.in_scope(T::Ruby, Scope::Default) {
                    self.generate_implied_end_tags(Some(T::Rtc));
                }
                self.insert_html(t);
            }
            T::Math | T::Svg => {
                self.reconstruct_formatting();
                let ns = if t.tag == T::Math { Ns::MathMl } else { Ns::Svg };
                self.insert_element(t, ns);
                if t.self_closing {
                    self.pop();
                }
            }
            T::Caption
            | T::Col
            | T::Colgroup
            | T::Frame
            | T::Head
            | T::Tbody
            | T::Td
            | T::Tfoot
            | T::Th
            | T::Thead
            | T::Tr => {}
            _ => {
                self.reconstruct_formatting();
                self.insert_html(t);
            }
        }
        Done
    }

    fn body_end(&mut self, t: T, name: &str) -> Flow {
        match t {
            T::Template => return self.in_head(&Tok::End(t, name)),
            T::Body => {
                if self.in_scope(T::Body, Scope::Default) {
                    self.mode = Mode::AfterBody;
                }
            }
            T::Html => {
                if self.in_scope(T::Body, Scope::Default) {
                    self.mode = Mode::AfterBody;
                    return Again;
                }
            }
            T::Address
            | T::Article
            | T::Aside
            | T::Blockquote
            | T::Button
            | T::Center
            | T::Details
            | T::Dialog
            | T::Dir
            | T::Div
            | T::Dl
            | T::Fieldset
            | T::Figcaption
            | T::Figure
            | T::Footer
            | T::Header
            | T::Hgroup
            | T::Listing
            | T::Main
            | T::Menu
            | T::Nav
            | T::Ol
            | T::Pre
            | T::Search
            | T::Section
            | T::Summary
            | T::Ul => {
                if self.in_scope(t, Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(t);
                }
            }
            T::Form => {
                if !self.has_open(T::Template) {
                    let node = self.form.take();
                    if let Some(node) = node
                        && self.in_scope_node(node)
                    {
                        self.generate_implied_end_tags(None);
                        self.remove_open(node);
                    }
                } else if self.in_scope(T::Form, Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(T::Form);
                }
            }
            T::P => {
                if !self.in_scope(T::P, Scope::Button) {
                    self.insert_bare(T::P);
                }
                self.close_p();
            }
            T::Li => {
                if self.in_scope(T::Li, Scope::ListItem) {
                    self.generate_implied_end_tags(Some(T::Li));
                    self.pop_until(T::Li);
                }
            }
            T::Dd | T::Dt => {
                if self.in_scope(t, Scope::Default) {
                    self.generate_implied_end_tags(Some(t));
                    self.pop_until(t);
                }
            }
            T::H1 | T::H2 | T::H3 | T::H4 | T::H5 | T::H6 => {
                const H: [T; 6] = [T::H1, T::H2, T::H3, T::H4, T::H5, T::H6];
                if self.in_scope_any(&H, Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until_any(&H);
                }
            }
            T::A
            | T::B
            | T::Big
            | T::Code
            | T::Em
            | T::Font
            | T::I
            | T::Nobr
            | T::S
            | T::Small
            | T::Strike
            | T::Strong
            | T::Tt
            | T::U => {
                if !self.adoption_agency(t, name) {
                    self.any_other_end(t, name);
                }
            }
            T::Applet | T::Marquee | T::Object => {
                if self.in_scope(t, Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(t);
                    self.clear_formatting_to_marker();
                }
            }
            T::Br => {
                self.body_start(&StartTag::bare(T::Br));
            }
            _ => self.any_other_end(t, name),
        }
        Done
    }

    fn any_other_end(&mut self, t: T, name: &str) {
        for i in (0..self.open.len()).rev() {
            let node = self.open[i];
            if self.matches_end(node, t, name) {
                self.generate_implied_end_tags(Some(t).filter(|&t| t != T::Other));
                self.pop_until_node(node);
                return;
            }
            if self.special(node) {
                return;
            }
        }
    }

    fn in_text(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Eof => {
                self.pop();
                self.mode = self.original;
                Again
            }
            Tok::End(..) => {
                self.pop();
                self.mode = self.original;
                Done
            }
            _ => Done,
        }
    }

    fn in_table(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => match t.tag {
                T::Caption => {
                    self.clear_to_table_context(&[T::Table]);
                    self.active.push(Formatting::Marker);
                    self.insert_html(t);
                    self.mode = Mode::InCaption;
                    Done
                }
                T::Colgroup => {
                    self.clear_to_table_context(&[T::Table]);
                    self.insert_html(t);
                    self.mode = Mode::InColumnGroup;
                    Done
                }
                T::Col => {
                    self.clear_to_table_context(&[T::Table]);
                    self.insert_bare(T::Colgroup);
                    self.mode = Mode::InColumnGroup;
                    Again
                }
                T::Tbody | T::Tfoot | T::Thead => {
                    self.clear_to_table_context(&[T::Table]);
                    self.insert_html(t);
                    self.mode = Mode::InTableBody;
                    Done
                }
                T::Td | T::Th | T::Tr => {
                    self.clear_to_table_context(&[T::Table]);
                    self.insert_bare(T::Tbody);
                    self.mode = Mode::InTableBody;
                    Again
                }
                T::Table => {
                    if !self.in_scope(T::Table, Scope::Table) {
                        return Done;
                    }
                    self.pop_until(T::Table);
                    self.reset_mode();
                    Again
                }
                T::Style | T::Script | T::Template => self.in_head(tok),
                T::Input if self.attr_is(t, "type", "hidden") => {
                    self.insert_html(t);
                    self.pop();
                    Done
                }
                T::Form => {
                    if !self.has_open(T::Template) && self.form.is_none() {
                        let id = self.insert_html(t);
                        self.form = Some(id);
                        self.pop();
                    }
                    Done
                }
                _ => self.table_anything_else(tok),
            },
            Tok::End(t, name) => match t {
                T::Table => {
                    if self.in_scope(T::Table, Scope::Table) {
                        self.pop_until(T::Table);
                        self.reset_mode();
                    }
                    Done
                }
                T::Body
                | T::Caption
                | T::Col
                | T::Colgroup
                | T::Html
                | T::Tbody
                | T::Td
                | T::Tfoot
                | T::Th
                | T::Thead
                | T::Tr => Done,
                T::Template => self.in_head(tok),
                _ => {
                    let _ = name;
                    self.table_anything_else(tok)
                }
            },
            Tok::Eof => self.in_body(tok),
        }
    }

    fn table_anything_else(&mut self, tok: &Tok<'_>) -> Flow {
        self.foster = true;
        let flow = self.in_body(tok);
        self.foster = false;
        flow
    }

    fn in_table_text(&mut self, _tok: &Tok<'_>) -> Flow {
        self.flush_table_text();
        Again
    }

    /// "In table text" for anything but text: insert the pending text (foster-parented when it
    /// is not all whitespace) and return to the original mode.
    fn flush_table_text(&mut self) {
        let text = std::mem::take(&mut self.table_text);
        if self.table_text_dirty {
            self.foster = true;
            self.body_text(&text);
            self.foster = false;
        } else {
            self.insert_text(&text);
        }
        self.table_text = text;
        self.table_text.clear();
        self.table_text_dirty = false;
        self.mode = self.original;
    }

    fn in_caption(&mut self, tok: &Tok<'_>) -> Flow {
        let close = |b: &mut Builder| -> bool {
            if !b.in_scope(T::Caption, Scope::Table) {
                return false;
            }
            b.generate_implied_end_tags(None);
            b.pop_until(T::Caption);
            b.clear_formatting_to_marker();
            b.mode = Mode::InTable;
            true
        };
        match tok {
            Tok::End(T::Caption, _) => {
                close(self);
                Done
            }
            Tok::Start(t)
                if matches!(
                    t.tag,
                    T::Caption | T::Col | T::Colgroup | T::Tbody | T::Td | T::Tfoot | T::Th | T::Thead | T::Tr
                ) =>
            {
                if close(self) {
                    Again
                } else {
                    Done
                }
            }
            Tok::End(T::Table, _) => {
                if close(self) {
                    Again
                } else {
                    Done
                }
            }
            Tok::End(
                T::Body | T::Col | T::Colgroup | T::Html | T::Tbody | T::Td | T::Tfoot | T::Th | T::Thead | T::Tr,
                _,
            ) => Done,
            _ => self.in_body(tok),
        }
    }

    fn in_column_group(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::Start(t) if t.tag == T::Col => {
                self.insert_html(t);
                self.pop();
                Done
            }
            Tok::End(T::Colgroup, _) => {
                if self.current_is(T::Colgroup) {
                    self.pop();
                    self.mode = Mode::InTable;
                }
                Done
            }
            Tok::End(T::Col, _) => Done,
            Tok::Start(t) if t.tag == T::Template => self.in_head(tok),
            Tok::End(T::Template, _) => self.in_head(tok),
            Tok::Eof => self.in_body(tok),
            _ => {
                if !self.current_is(T::Colgroup) {
                    return Done;
                }
                self.pop();
                self.mode = Mode::InTable;
                Again
            }
        }
    }

    fn in_table_body(&mut self, tok: &Tok<'_>) -> Flow {
        const SECTIONS: [T; 3] = [T::Tbody, T::Thead, T::Tfoot];
        match tok {
            Tok::Start(t) if t.tag == T::Tr => {
                self.clear_to_table_context(&SECTIONS);
                self.insert_html(t);
                self.mode = Mode::InRow;
                Done
            }
            Tok::Start(t) if matches!(t.tag, T::Th | T::Td) => {
                self.clear_to_table_context(&SECTIONS);
                self.insert_bare(T::Tr);
                self.mode = Mode::InRow;
                Again
            }
            Tok::End(t, _) if SECTIONS.contains(t) => {
                if self.in_scope(*t, Scope::Table) {
                    self.clear_to_table_context(&SECTIONS);
                    self.pop();
                    self.mode = Mode::InTable;
                }
                Done
            }
            Tok::Start(t) if matches!(t.tag, T::Caption | T::Col | T::Colgroup | T::Tbody | T::Tfoot | T::Thead) => {
                self.table_body_leave()
            }
            Tok::End(T::Table, _) => self.table_body_leave(),
            Tok::End(T::Body | T::Caption | T::Col | T::Colgroup | T::Html | T::Td | T::Th | T::Tr, _) => Done,
            _ => self.in_table(tok),
        }
    }

    fn table_body_leave(&mut self) -> Flow {
        if !self.in_scope_any(&[T::Tbody, T::Thead, T::Tfoot], Scope::Table) {
            return Done;
        }
        self.clear_to_table_context(&[T::Tbody, T::Thead, T::Tfoot]);
        self.pop();
        self.mode = Mode::InTable;
        Again
    }

    fn in_row(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Start(t) if matches!(t.tag, T::Th | T::Td) => {
                self.clear_to_table_context(&[T::Tr]);
                self.insert_html(t);
                self.mode = Mode::InCell;
                self.active.push(Formatting::Marker);
                Done
            }
            Tok::End(T::Tr, _) => {
                if self.in_scope(T::Tr, Scope::Table) {
                    self.clear_to_table_context(&[T::Tr]);
                    self.pop();
                    self.mode = Mode::InTableBody;
                }
                Done
            }
            Tok::Start(t)
                if matches!(t.tag, T::Caption | T::Col | T::Colgroup | T::Tbody | T::Tfoot | T::Thead | T::Tr) =>
            {
                self.row_leave()
            }
            Tok::End(T::Table, _) => self.row_leave(),
            Tok::End(t, _) if matches!(t, T::Tbody | T::Tfoot | T::Thead) => {
                if !self.in_scope(*t, Scope::Table) {
                    return Done;
                }
                self.row_leave()
            }
            Tok::End(T::Body | T::Caption | T::Col | T::Colgroup | T::Html | T::Td | T::Th, _) => Done,
            _ => self.in_table(tok),
        }
    }

    fn row_leave(&mut self) -> Flow {
        if !self.in_scope(T::Tr, Scope::Table) {
            return Done;
        }
        self.clear_to_table_context(&[T::Tr]);
        self.pop();
        self.mode = Mode::InTableBody;
        Again
    }

    fn close_cell(&mut self) {
        self.generate_implied_end_tags(None);
        self.pop_until_any(&[T::Td, T::Th]);
        self.clear_formatting_to_marker();
        self.mode = Mode::InRow;
    }

    fn in_cell(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::End(t, _) if matches!(t, T::Td | T::Th) => {
                if self.in_scope(*t, Scope::Table) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(*t);
                    self.clear_formatting_to_marker();
                    self.mode = Mode::InRow;
                }
                Done
            }
            Tok::Start(t)
                if matches!(
                    t.tag,
                    T::Caption | T::Col | T::Colgroup | T::Tbody | T::Td | T::Tfoot | T::Th | T::Thead | T::Tr
                ) =>
            {
                if !self.in_scope_any(&[T::Td, T::Th], Scope::Table) {
                    return Done;
                }
                self.close_cell();
                Again
            }
            Tok::End(T::Body | T::Caption | T::Col | T::Colgroup | T::Html, _) => Done,
            Tok::End(t, _) if matches!(t, T::Table | T::Tbody | T::Tfoot | T::Thead | T::Tr) => {
                if !self.in_scope(*t, Scope::Table) {
                    return Done;
                }
                self.close_cell();
                Again
            }
            _ => self.in_body(tok),
        }
    }

    fn in_select(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => match t.tag {
                T::Html => self.in_body(tok),
                T::Option => {
                    if self.current_is(T::Option) {
                        self.pop();
                    }
                    self.insert_html(t);
                    Done
                }
                T::Optgroup | T::Hr => {
                    if self.current_is(T::Option) {
                        self.pop();
                    }
                    if self.current_is(T::Optgroup) {
                        self.pop();
                    }
                    self.insert_html(t);
                    if t.tag == T::Hr {
                        self.pop();
                    }
                    Done
                }
                T::Select => {
                    if self.in_scope(T::Select, Scope::Select) {
                        self.pop_until(T::Select);
                        self.reset_mode();
                    }
                    Done
                }
                T::Input | T::Keygen | T::Textarea => {
                    if !self.in_scope(T::Select, Scope::Select) {
                        return Done;
                    }
                    self.pop_until(T::Select);
                    self.reset_mode();
                    Again
                }
                T::Script | T::Template => self.in_head(tok),
                // Inserted with its content as raw text, not ignored as HTML has it (Prowlarr
                // 3.1, AngleSharp 1.7.2).
                T::Xmp => {
                    self.raw_text(t, State::Rawtext);
                    Done
                }
                _ => Done,
            },
            Tok::End(t, _) => match t {
                T::Optgroup => {
                    let n = self.open.len();
                    if self.current_is(T::Option) && n >= 2 && self.is(self.open[n - 2], T::Optgroup) {
                        self.pop();
                    }
                    if self.current_is(T::Optgroup) {
                        self.pop();
                    }
                    Done
                }
                T::Option => {
                    if self.current_is(T::Option) {
                        self.pop();
                    }
                    Done
                }
                T::Select => {
                    if self.in_scope(T::Select, Scope::Select) {
                        self.pop_until(T::Select);
                        self.reset_mode();
                    }
                    Done
                }
                T::Template => self.in_head(tok),
                _ => Done,
            },
            Tok::Eof => self.in_body(tok),
        }
    }

    fn in_select_in_table(&mut self, tok: &Tok<'_>) -> Flow {
        const TABLE: [T; 8] = [T::Caption, T::Table, T::Tbody, T::Tfoot, T::Thead, T::Tr, T::Td, T::Th];
        match tok {
            Tok::Start(t) if TABLE.contains(&t.tag) => {
                self.pop_until(T::Select);
                self.reset_mode();
                Again
            }
            Tok::End(t, _) if TABLE.contains(t) => {
                if !self.in_scope(*t, Scope::Table) {
                    return Done;
                }
                self.pop_until(T::Select);
                self.reset_mode();
                Again
            }
            _ => self.in_select(tok),
        }
    }

    fn in_template(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(_) | Tok::Doctype(_) => self.in_body(tok),
            Tok::Start(t) => {
                let next = match t.tag {
                    T::Base
                    | T::Basefont
                    | T::Bgsound
                    | T::Link
                    | T::Meta
                    | T::Noframes
                    | T::Script
                    | T::Style
                    | T::Template
                    | T::Title => {
                        return self.in_head(tok);
                    }
                    T::Caption | T::Colgroup | T::Tbody | T::Tfoot | T::Thead => Mode::InTable,
                    T::Col => Mode::InColumnGroup,
                    T::Tr => Mode::InTableBody,
                    T::Td | T::Th => Mode::InRow,
                    _ => Mode::InBody,
                };
                self.template_modes.pop();
                self.template_modes.push(next);
                self.mode = next;
                Again
            }
            Tok::End(T::Template, _) => self.in_head(tok),
            Tok::End(..) => Done,
            Tok::Eof => {
                if !self.has_open(T::Template) {
                    return Done;
                }
                self.pop_until(T::Template);
                self.clear_formatting_to_marker();
                self.template_modes.pop();
                self.reset_mode();
                Again
            }
        }
    }

    fn after_body(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                let html = self.open[0];
                self.insert_comment(c, Some((html, None)));
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::End(T::Html, _) => {
                self.mode = Mode::AfterAfterBody;
                Done
            }
            Tok::Eof => Done,
            _ => {
                self.mode = Mode::InBody;
                Again
            }
        }
    }

    fn in_frameset(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => match t.tag {
                T::Html => self.in_body(tok),
                T::Frameset => {
                    self.insert_html(t);
                    Done
                }
                T::Frame => {
                    self.insert_html(t);
                    self.pop();
                    Done
                }
                T::Noframes => self.in_head(tok),
                _ => Done,
            },
            Tok::End(T::Frameset, _) => {
                if !self.current_is(T::Html) {
                    self.pop();
                    if !self.current_is(T::Frameset) {
                        self.mode = Mode::AfterFrameset;
                    }
                }
                Done
            }
            _ => Done,
        }
    }

    fn after_frameset(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::End(T::Html, _) => {
                self.mode = Mode::AfterAfterFrameset;
                Done
            }
            Tok::Start(t) if t.tag == T::Noframes => self.in_head(tok),
            _ => Done,
        }
    }

    fn after_after_body(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, Some((DOCUMENT, None)));
                Done
            }
            Tok::Doctype(_) => self.in_body(tok),
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::Eof => Done,
            _ => {
                self.mode = Mode::InBody;
                Again
            }
        }
    }

    fn after_after_frameset(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, Some((DOCUMENT, None)));
                Done
            }
            Tok::Doctype(_) => self.in_body(tok),
            Tok::Start(t) if t.tag == T::Html => self.in_body(tok),
            Tok::Start(t) if t.tag == T::Noframes => self.in_head(tok),
            _ => Done,
        }
    }

    fn foreign(&mut self, tok: &Tok<'_>) -> Flow {
        match tok {
            Tok::Comment(c) => {
                self.insert_comment(c, None);
                Done
            }
            Tok::Doctype(_) => Done,
            Tok::Start(t) => {
                let breakout = matches!(
                    t.tag,
                    T::B | T::Big
                        | T::Blockquote
                        | T::Body
                        | T::Br
                        | T::Center
                        | T::Code
                        | T::Dd
                        | T::Div
                        | T::Dl
                        | T::Dt
                        | T::Em
                        | T::Embed
                        | T::H1
                        | T::H2
                        | T::H3
                        | T::H4
                        | T::H5
                        | T::H6
                        | T::Head
                        | T::Hr
                        | T::I
                        | T::Img
                        | T::Li
                        | T::Listing
                        | T::Menu
                        | T::Meta
                        | T::Nobr
                        | T::Ol
                        | T::P
                        | T::Pre
                        | T::Ruby
                        | T::S
                        | T::Small
                        | T::Span
                        | T::Strong
                        | T::Strike
                        | T::Sub
                        | T::Sup
                        | T::Table
                        | T::Tt
                        | T::U
                        | T::Ul
                        | T::Var
                ) || (t.tag == T::Font && ["color", "face", "size"].iter().any(|a| self.has_attr(t, a)));
                if breakout {
                    self.pop_to_html_content();
                    return self.step(self.mode, tok);
                }
                let ns = self.info[self.current()].ns;
                self.insert_element(t, ns);
                if t.self_closing {
                    self.pop();
                }
                Done
            }
            Tok::End(t, name) => {
                if matches!(t, T::Br | T::P) {
                    self.pop_to_html_content();
                    return self.step(self.mode, tok);
                }
                let cur = self.current();
                if *t == T::Script && self.info[cur].ns == Ns::Svg && self.tag(cur) == T::Script {
                    self.pop();
                    return Done;
                }
                let mut i = self.open.len() - 1;
                loop {
                    let node = self.open[i];
                    if i == 0 {
                        return Done;
                    }
                    if self.local(node).eq_ignore_ascii_case(name) {
                        self.open.truncate(i);
                        return Done;
                    }
                    i -= 1;
                    if self.info[self.open[i]].ns == Ns::Html {
                        return self.step(self.mode, tok);
                    }
                }
            }
            Tok::Eof => self.step(self.mode, tok),
        }
    }

    fn pop_to_html_content(&mut self) {
        while let Some(&c) = self.open.last() {
            if self.info[c].ns == Ns::Html || self.mathml_text_ip(c) || self.html_ip(c) {
                break;
            }
            self.open.pop();
        }
    }
}

fn svg_attribute(name: &str) -> Option<&'static str> {
    Some(match name {
        "attributename" => "attributeName",
        "attributetype" => "attributeType",
        "basefrequency" => "baseFrequency",
        "baseprofile" => "baseProfile",
        "calcmode" => "calcMode",
        "clippathunits" => "clipPathUnits",
        "diffuseconstant" => "diffuseConstant",
        "edgemode" => "edgeMode",
        "filterunits" => "filterUnits",
        "glyphref" => "glyphRef",
        "gradienttransform" => "gradientTransform",
        "gradientunits" => "gradientUnits",
        "kernelmatrix" => "kernelMatrix",
        "kernelunitlength" => "kernelUnitLength",
        "keypoints" => "keyPoints",
        "keysplines" => "keySplines",
        "keytimes" => "keyTimes",
        "lengthadjust" => "lengthAdjust",
        "limitingconeangle" => "limitingConeAngle",
        "markerheight" => "markerHeight",
        "markerunits" => "markerUnits",
        "markerwidth" => "markerWidth",
        "maskcontentunits" => "maskContentUnits",
        "maskunits" => "maskUnits",
        "numoctaves" => "numOctaves",
        "pathlength" => "pathLength",
        "patterncontentunits" => "patternContentUnits",
        "patterntransform" => "patternTransform",
        "patternunits" => "patternUnits",
        "pointsatx" => "pointsAtX",
        "pointsaty" => "pointsAtY",
        "pointsatz" => "pointsAtZ",
        "preservealpha" => "preserveAlpha",
        "preserveaspectratio" => "preserveAspectRatio",
        "primitiveunits" => "primitiveUnits",
        "refx" => "refX",
        "refy" => "refY",
        "repeatcount" => "repeatCount",
        "repeatdur" => "repeatDur",
        "requiredextensions" => "requiredExtensions",
        "requiredfeatures" => "requiredFeatures",
        "specularconstant" => "specularConstant",
        "specularexponent" => "specularExponent",
        "spreadmethod" => "spreadMethod",
        "startoffset" => "startOffset",
        "stddeviation" => "stdDeviation",
        "stitchtiles" => "stitchTiles",
        "surfacescale" => "surfaceScale",
        "systemlanguage" => "systemLanguage",
        "tablevalues" => "tableValues",
        "targetx" => "targetX",
        "targety" => "targetY",
        "textlength" => "textLength",
        "viewbox" => "viewBox",
        "viewtarget" => "viewTarget",
        "xchannelselector" => "xChannelSelector",
        "ychannelselector" => "yChannelSelector",
        "zoomandpan" => "zoomAndPan",
        _ => return None,
    })
}

/// The document's mode from its DOCTYPE ("13.2.6.4.1 The initial insertion mode").
fn quirks_of(d: &Doctype) -> Quirks {
    const QUIRKY_PREFIXES: [&str; 55] = [
        "+//silmaril//dtd html pro v0r11 19970101//",
        "-//as//dtd html 3.0 aswedit + extensions//",
        "-//advasoft ltd//dtd html 3.0 aswedit + extensions//",
        "-//ietf//dtd html 2.0 level 1//",
        "-//ietf//dtd html 2.0 level 2//",
        "-//ietf//dtd html 2.0 strict level 1//",
        "-//ietf//dtd html 2.0 strict level 2//",
        "-//ietf//dtd html 2.0 strict//",
        "-//ietf//dtd html 2.0//",
        "-//ietf//dtd html 2.1e//",
        "-//ietf//dtd html 3.0//",
        "-//ietf//dtd html 3.2 final//",
        "-//ietf//dtd html 3.2//",
        "-//ietf//dtd html 3//",
        "-//ietf//dtd html level 0//",
        "-//ietf//dtd html level 1//",
        "-//ietf//dtd html level 2//",
        "-//ietf//dtd html level 3//",
        "-//ietf//dtd html strict level 0//",
        "-//ietf//dtd html strict level 1//",
        "-//ietf//dtd html strict level 2//",
        "-//ietf//dtd html strict level 3//",
        "-//ietf//dtd html strict//",
        "-//ietf//dtd html//",
        "-//metrius//dtd metrius presentational//",
        "-//microsoft//dtd internet explorer 2.0 html strict//",
        "-//microsoft//dtd internet explorer 2.0 html//",
        "-//microsoft//dtd internet explorer 2.0 tables//",
        "-//microsoft//dtd internet explorer 3.0 html strict//",
        "-//microsoft//dtd internet explorer 3.0 html//",
        "-//microsoft//dtd internet explorer 3.0 tables//",
        "-//netscape comm. corp.//dtd html//",
        "-//netscape comm. corp.//dtd strict html//",
        "-//o'reilly and associates//dtd html 2.0//",
        "-//o'reilly and associates//dtd html extended 1.0//",
        "-//o'reilly and associates//dtd html extended relaxed 1.0//",
        "-//sq//dtd html 2.0 hotmetal + extensions//",
        "-//softquad software//dtd hotmetal pro 6.0::19990601::extensions to html 4.0//",
        "-//softquad//dtd hotmetal pro 4.0::19971010::extensions to html 4.0//",
        "-//spyglass//dtd html 2.0 extended//",
        "-//sun microsystems corp.//dtd hotjava html//",
        "-//sun microsystems corp.//dtd hotjava strict html//",
        "-//w3c//dtd html 3 1995-03-24//",
        "-//w3c//dtd html 3.2 draft//",
        "-//w3c//dtd html 3.2 final//",
        "-//w3c//dtd html 3.2//",
        "-//w3c//dtd html 3.2s draft//",
        "-//w3c//dtd html 4.0 frameset//",
        "-//w3c//dtd html 4.0 transitional//",
        "-//w3c//dtd html experimental 19960712//",
        "-//w3c//dtd html experimental 970421//",
        "-//w3c//dtd w3 html//",
        "-//w3o//dtd w3 html 3.0//",
        "-//webtechs//dtd mozilla html 2.0//",
        "-//webtechs//dtd mozilla html//",
    ];
    if d.force_quirks || d.name.as_deref() != Some("html") {
        return Quirks::Full;
    }
    let public = d.public_id.as_deref().map(str::to_ascii_lowercase);
    let system = d.system_id.as_deref().map(str::to_ascii_lowercase);
    let p = public.as_deref().unwrap_or("");
    let starts = |prefix: &str| public.is_some() && p.starts_with(prefix);
    if public.is_some()
        && (p == "-//w3o//dtd w3 html strict 3.0//en//" || p == "-/w3c/dtd html 4.0 transitional/en" || p == "html")
    {
        return Quirks::Full;
    }
    if system.as_deref() == Some("http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd") {
        return Quirks::Full;
    }
    if QUIRKY_PREFIXES.iter().any(|q| starts(q)) {
        return Quirks::Full;
    }
    let html401 = starts("-//w3c//dtd html 4.01 frameset//") || starts("-//w3c//dtd html 4.01 transitional//");
    if system.is_none() && html401 {
        return Quirks::Full;
    }
    if starts("-//w3c//dtd xhtml 1.0 frameset//")
        || starts("-//w3c//dtd xhtml 1.0 transitional//")
        || (system.is_some() && html401)
    {
        return Quirks::Limited;
    }
    Quirks::No
}

impl Sink for Builder {
    fn start_tag(&mut self, tag: &mut Tag<'_>) -> Option<State> {
        let tag: &Tag<'_> = tag;
        let (first, count) = (tag.first_attr(), tag.attr_count() as u32);
        let t = StartTag {
            tag: T::of(tag.name()),
            name: tag.name(),
            attrs: (first, count),
            self_closing: tag.self_closing,
        };
        self.switch_to = None;
        self.attrs_taken = false;
        let text_end = self.doc.strings.len();
        self.dispatch(&Tok::Start(t));
        if !self.attrs_taken {
            self.drop_untaken_attrs(first, count, text_end);
        }
        self.switch_to.take()
    }

    fn end_tag(&mut self, tag: &mut Tag<'_>) {
        let name = tag.name();
        self.dispatch(&Tok::End(T::of(name), name));
    }

    fn text(&mut self, text: &str) {
        self.dispatch_text(text);
    }

    fn comment(&mut self, text: &str) {
        self.dispatch(&Tok::Comment(text));
    }

    fn doctype(&mut self, doctype: Doctype) {
        self.dispatch(&Tok::Doctype(&doctype));
    }

    fn eof(&mut self) {
        self.dispatch(&Tok::Eof);
        self.open.clear();
    }

    fn cdata_allowed(&self) -> bool {
        self.open.last().is_some_and(|&c| self.info[c].ns != Ns::Html)
    }

    fn attrs(&mut self) -> Attrs<'_> {
        Attrs { text: &mut self.doc.strings, spans: &mut self.doc.attrs }
    }
}

/// Whether a lowercase local name is a valid custom element name (HTML's "valid custom element
/// name", whose characters it reads as any but ASCII upper case).
fn is_custom_element_name(name: &str) -> bool {
    const RESERVED: [&str; 8] = [
        "annotation-xml",
        "color-profile",
        "font-face",
        "font-face-src",
        "font-face-uri",
        "font-face-format",
        "font-face-name",
        "missing-glyph",
    ];
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('-')
        && !name.contains(|c: char| c.is_ascii_uppercase())
        && !RESERVED.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_name_finds_its_id_and_nothing_else_does() {
        for (name, &t) in TAG_NAMES.iter().zip(TAG_VALUES) {
            assert_eq!(T::of(name), t, "{name}");
            assert_eq!(t.name(), Some(*name));
        }
        for other in [
            "",
            "x",
            "ab",
            "tablex",
            "tabl",
            "Table",
            "TD",
            "annotation-xmlx",
            "foreignObject",
            "divdivdivdivdivdiv",
            "td\0",
        ] {
            assert_eq!(T::of(other), T::Other, "{other:?}");
        }
        let known = |n: &str| TAG_NAMES.iter().position(|&k| k == n).map_or(T::Other, |i| TAG_VALUES[i]);
        for name in TAG_NAMES {
            let b = name.as_bytes();
            for at in 0..b.len() {
                let mut c = b.to_vec();
                c[at] = if c[at] == b'z' { b'y' } else { b'z' };
                let c = String::from_utf8(c).expect("ASCII");
                assert_eq!(T::of(&c), known(&c), "{c}");
            }
            for c in [&name[..name.len() - 1], &format!("{name}a"), &format!("{name}\0")] {
                assert_eq!(T::of(c), known(c), "{c:?}");
            }
        }
    }
}
