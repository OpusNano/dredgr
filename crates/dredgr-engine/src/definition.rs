//! The typed model of a Cardigann definition and its strict loader.
//!
//! Strict means: every key the loader does not know, every value of the wrong shape and every
//! missing required part becomes a [`Diagnostic`]. Nothing is skipped silently, because a
//! definition that is only half understood fails without anyone noticing.
//!
//! Everything that can be compiled is compiled once, here, and kept in the model next to the text
//! that was written: values the flows render are [`Tpl`]s, filters carry their compiled
//! [`crate::filter::Filter`], and the selectors of JSON definitions their compiled
//! [`crate::json::Selector`] or CSS [`crate::css::Selector`]. A definition that loads clean
//! therefore has no template, filter or selector that fails to compile, and nothing is compiled a
//! second time when it runs.

use std::fmt;
use std::ops::Deref;

use crate::template::Template;
use crate::yaml::{self, Node, Scalar};

/// A value as the definition wrote it, compiled as a template. Text without `{{` compiles to a
/// literal that renders without work. Equality compares the text.
#[derive(Clone)]
pub struct Tpl {
    text: String,
    /// `None` when the value renders as its text.
    template: Option<Template>,
}

impl Tpl {
    /// Compile `text`; on failure the error is returned and nothing is kept.
    pub fn compile(text: &str) -> Result<Tpl, crate::template::TemplateError> {
        let template = Template::compile(text)?;
        let template = (template.literal() != Some(text)).then_some(template);
        Ok(Tpl { text: text.to_string(), template })
    }

    /// A value that renders as written, for text that must never be read as a template.
    pub fn verbatim(text: &str) -> Tpl {
        Tpl { text: text.to_string(), template: None }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The compiled template; `None` when the value renders as written.
    pub fn template(&self) -> Option<&Template> {
        self.template.as_ref()
    }

    pub fn render(&self, ctx: &dyn crate::template::Context) -> Result<String, crate::template::RenderError> {
        let mut out = String::new();
        self.render_into(ctx, &mut out)?;
        Ok(out)
    }

    /// Render into a buffer, appending, with what each action prints written through `print`.
    pub fn render_printing(
        &self,
        ctx: &dyn crate::template::Context,
        out: &mut String,
        print: crate::template::Printer,
    ) -> Result<(), crate::template::RenderError> {
        match &self.template {
            Some(t) => t.render_printing(ctx, out, print),
            None => {
                out.push_str(&self.text);
                Ok(())
            }
        }
    }

    /// Render into a buffer, appending.
    pub fn render_into(
        &self,
        ctx: &dyn crate::template::Context,
        out: &mut String,
    ) -> Result<(), crate::template::RenderError> {
        match &self.template {
            Some(t) => t.render_into(ctx, out),
            None => {
                out.push_str(&self.text);
                Ok(())
            }
        }
    }
}

impl Default for Tpl {
    fn default() -> Tpl {
        Tpl::verbatim("")
    }
}

impl Deref for Tpl {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl PartialEq for Tpl {
    fn eq(&self, other: &Tpl) -> bool {
        self.text == other.text
    }
}

impl Eq for Tpl {}

impl PartialEq<str> for Tpl {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Tpl {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl fmt::Debug for Tpl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.text, f)
    }
}

/// A selector as written, and compiled: as a JSON selector in the search of a JSON definition,
/// as a CSS selector everywhere else. A templated selector can only be compiled once rendered,
/// at run time, and has neither.
#[derive(Clone, Default)]
pub struct Sel {
    pub text: Tpl,
    compiled: CompiledSel,
}

#[derive(Clone, Default)]
enum CompiledSel {
    #[default]
    None,
    Json(crate::json::Selector),
    Css(crate::css::Selector),
}

impl Sel {
    /// A selector not compiled (yet): templated, or compiled later by the caller.
    pub fn new(text: Tpl) -> Sel {
        Sel { text, compiled: CompiledSel::None }
    }

    /// The compiled JSON form, when the loader compiled it.
    pub fn json(&self) -> Option<&crate::json::Selector> {
        match &self.compiled {
            CompiledSel::Json(c) => Some(c),
            _ => None,
        }
    }

    /// The compiled CSS form, when the loader compiled it.
    pub fn css(&self) -> Option<&crate::css::Selector> {
        match &self.compiled {
            CompiledSel::Css(c) => Some(c),
            _ => None,
        }
    }
}

impl Deref for Sel {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl PartialEq for Sel {
    fn eq(&self, other: &Sel) -> bool {
        self.text == other.text
    }
}

impl Eq for Sel {}

impl fmt::Debug for Sel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.text.as_str(), f)
    }
}

/// Ordered name/value pairs whose values are rendered (inputs, `case`).
pub type TplPairs = Vec<(String, Tpl)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The definition cannot be trusted to behave as its author intended.
    Error,
    /// Understood, but unusual enough to be worth a look.
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Where in the definition, as a key path such as `search.fields.title.filters[1].args`.
    pub path: String,
    /// 1-based line in the YAML source.
    pub line: usize,
    pub message: String,
}

/// Ordered key/value pairs. Order is kept everywhere because it is observable: inputs are sent,
/// and fields evaluated, in the order written.
pub type Pairs = Vec<(String, String)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privacy {
    Public,
    SemiPrivate,
    Private,
}

/// The address an indexer at `base` reaches its site at: the first of `links` when `base` is
/// exactly one of `legacy` (letter case, the trailing slash and the scheme count, as Prowlarr
/// compares: `compare_legacy`), else `base` itself. Definitions (`links`, `legacylinks`)
/// and native trackers (`links`, `legacy`) follow the same rule.
pub fn current_link<'a>(base: &'a str, links: &'a [impl AsRef<str>], legacy: &[impl AsRef<str>]) -> &'a str {
    match links.first() {
        Some(first) if legacy.iter().any(|l| l.as_ref() == base) => first.as_ref(),
        _ => base,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definition {
    pub id: String,
    pub replaces: Vec<String>,
    pub name: String,
    pub description: String,
    pub language: String,
    pub privacy: Option<Privacy>,
    pub encoding: String,
    pub follow_redirect: bool,
    /// Defaults to true when absent.
    pub test_link_torrent: bool,
    /// Seconds between requests to the site.
    pub request_delay: Option<f64>,
    pub links: Vec<String>,
    pub legacy_links: Vec<String>,
    pub certificates: Vec<String>,
    pub caps: Caps,
    /// `None` when the definition has no `settings` key at all, which means "username and
    /// password". An empty list means "no settings".
    pub settings: Option<Vec<Setting>>,
    pub login: Option<Login>,
    pub search: Search,
    pub download: Option<Download>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// The short form: tracker category id to category name.
    pub categories: Pairs,
    pub category_mappings: Vec<CategoryMapping>,
    pub modes: Modes,
    pub allow_raw_search: bool,
    pub allow_tv_search_imdb: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategoryMapping {
    pub id: String,
    pub cat: String,
    pub desc: Option<String>,
    pub default: bool,
}

/// Supported parameters per search mode; `None` means the mode is not offered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub search: Option<Vec<String>>,
    pub tv_search: Option<Vec<String>>,
    pub movie_search: Option<Vec<String>>,
    pub music_search: Option<Vec<String>>,
    pub book_search: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setting {
    pub name: String,
    pub kind: String,
    pub label: Option<String>,
    pub default: Option<String>,
    pub options: Pairs,
    pub defaults: Vec<String>,
}

impl Setting {
    /// Whether a select's or multi-select's default is among its options (any other kind: true).
    /// Upstream, korsar's `sort` (default `t`) and rousi-pro's `type` (`DESC`; options `desc`,
    /// `asc`) are not: Prowlarr fails every search of such an indexer until the user picks an
    /// option, so an indexer of them must choose one.
    pub fn default_offered(&self) -> bool {
        let offered = |v: &str| self.options.iter().any(|(o, _)| o == v);
        match self.kind.as_str() {
            "select" => self.default.as_deref().is_some_and(offered),
            "multi-select" => self.defaults.iter().all(|v| offered(v)),
            _ => true,
        }
    }
}

impl Definition {
    /// The first select or multi-select whose default is not among its options and that
    /// `is_set` says the indexer leaves unset ([`Setting::default_offered`]): the definition gives
    /// no value to search with, so the indexer cannot run until one is chosen.
    pub fn unchosen(&self, is_set: impl Fn(&str) -> bool) -> Option<&Setting> {
        self.settings.as_deref()?.iter().find(|s| !s.default_offered() && !is_set(&s.name))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub name: String,
    pub args: Vec<String>,
    /// `None` only when the loader reported that it does not compile.
    pub compiled: Option<crate::filter::Filter>,
}

impl PartialEq for Filter {
    fn eq(&self, other: &Filter) -> bool {
        self.name == other.name && self.args == other.args
    }
}

impl Eq for Filter {}

/// How to get one value out of a page or a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selector {
    pub selector: Option<Sel>,
    /// Taken as written, never rendered (observed in Prowlarr).
    pub attribute: Option<String>,
    pub optional: bool,
    pub text: Option<Tpl>,
    pub filters: Vec<Filter>,
    /// `None` when none of its keys is given.
    pub more: Option<Box<SelectorMore>>,
}

/// The keys of a [`Selector`] that few fields use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectorMore {
    pub default: Option<Tpl>,
    /// For HTML the keys are selectors; for JSON they are values compared with the selected text.
    pub case: TplPairs,
    /// The `case` keys compiled as CSS selectors, in the same order, where the keys are
    /// selectors (HTML); empty otherwise.
    pub case_css: Vec<crate::css::Selector>,
    pub remove: Option<Sel>,
}

impl Selector {
    pub fn default(&self) -> Option<&Tpl> {
        self.more.as_ref().and_then(|m| m.default.as_ref())
    }

    pub fn case(&self) -> &[(String, Tpl)] {
        self.more.as_ref().map_or(&[], |m| &m.case)
    }

    pub fn case_css(&self) -> &[crate::css::Selector] {
        self.more.as_ref().map_or(&[], |m| &m.case_css)
    }

    pub fn remove(&self) -> Option<&Sel> {
        self.more.as_ref().and_then(|m| m.remove.as_ref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ErrorCheck {
    pub path: Option<Tpl>,
    pub selector: Sel,
    pub message: Option<Selector>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Login {
    pub method: Option<String>,
    pub cookies: Vec<String>,
    pub path: Option<Tpl>,
    pub submit_path: Option<Tpl>,
    pub form: Option<Sel>,
    pub captcha: Option<Captcha>,
    pub inputs: TplPairs,
    /// When true, on a `form` login, the keys of `inputs` are CSS selectors over the login page
    /// and each field is the `name` of the element one finds; a `post` login sends them
    /// as names.
    pub selectors: bool,
    pub selector_inputs: Vec<(String, Selector)>,
    pub get_selector_inputs: Vec<(String, Selector)>,
    pub error: Vec<ErrorCheck>,
    pub test: Option<PageTest>,
    pub headers: Vec<(String, Vec<Tpl>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Captcha {
    pub kind: String,
    pub selector: String,
    pub input: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageTest {
    pub path: String,
    pub selector: Option<Sel>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    pub paths: Vec<SearchPath>,
    pub allow_empty_inputs: bool,
    pub inputs: TplPairs,
    pub headers: Vec<(String, Vec<Tpl>)>,
    pub keywords_filters: Vec<Filter>,
    pub error: Vec<ErrorCheck>,
    pub preprocessing_filters: Vec<Filter>,
    pub rows: Rows,
    pub fields: Vec<Field>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponseKind {
    #[default]
    Html,
    Json,
    Xml,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchPath {
    pub path: Tpl,
    /// As written: not a template (observed 2026-11-13, `cargo xtask corpus`, bangumi-moe: a
    /// templated method that renders `post` is sent as GET).
    pub method: Option<String>,
    pub follow_redirect: bool,
    /// Tracker category ids that select this path; a leading `!` entry negates the list.
    pub categories: Vec<String>,
    pub inputs: TplPairs,
    /// Defaults to true when absent.
    pub inherit_inputs: bool,
    pub query_separator: Option<String>,
    pub response: ResponseKind,
    pub no_results_message: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    pub selector: Option<Sel>,
    pub attribute: Option<Sel>,
    pub filters: Vec<Filter>,
    /// Number of following row elements merged into each row.
    pub after: Option<u32>,
    pub date_headers: Option<Selector>,
    pub multiple: bool,
    pub missing_attribute_equals_no_results: bool,
    pub count: Option<Selector>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    /// The name before any `|modifier`, e.g. `title` or `_id`.
    pub name: String,
    /// Modifiers after `|`, e.g. `append`.
    pub modifiers: Vec<String>,
    pub selector: Selector,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Download {
    pub method: Option<String>,
    pub before: Option<Before>,
    pub selectors: Vec<DownloadSelector>,
    pub infohash: Option<InfoHash>,
    pub headers: Vec<(String, Vec<Tpl>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Before {
    pub path: Option<Tpl>,
    pub path_selector: Option<DownloadSelector>,
    pub method: Option<String>,
    pub inputs: TplPairs,
    pub query_separator: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadSelector {
    /// Compiled as CSS unless templated (the page a download block reads is HTML, or JSON read
    /// as HTML text: magnetdownload's `:root`).
    pub selector: Option<Sel>,
    pub attribute: Option<String>,
    pub use_before_response: bool,
    pub filters: Vec<Filter>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InfoHash {
    pub hash: Option<DownloadSelector>,
    pub title: Option<DownloadSelector>,
    pub use_before_response: bool,
}

/// The result of loading one definition file.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// Present whenever the file is a YAML mapping, even if diagnostics were raised. Check
    /// [`Loaded::has_errors`] before using it.
    pub definition: Option<Definition>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Loaded {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }
}

/// Load a definition from YAML text.
pub fn load(yaml_text: &str) -> Loaded {
    let mut loader = Loader::default();
    let definition = match yaml::parse(yaml_text) {
        Err(e) => {
            loader.error("", e.line, format!("not valid YAML: {}", e.message));
            None
        }
        Ok(root) => loader.definition(&root),
    };
    Loaded { definition, diagnostics: loader.diagnostics }
}

const FIELD_NAMES: &[&str] = &[
    "download",
    "magnet",
    "infohash",
    "details",
    "comments",
    "title",
    "description",
    "category",
    "categorydesc",
    "size",
    "leechers",
    "seeders",
    "date",
    "files",
    "grabs",
    "downloadvolumefactor",
    "uploadvolumefactor",
    "minimumratio",
    "minimumseedtime",
    "imdb",
    "imdbid",
    "tmdbid",
    "rageid",
    "tvdbid",
    "tvmazeid",
    "traktid",
    "doubanid",
    "poster",
    "genre",
    "year",
    "author",
    "booktitle",
    "publisher",
    "album",
    "artist",
    "label",
    "track",
];

#[derive(Default)]
struct Loader {
    diagnostics: Vec<Diagnostic>,
}

/// A mapping being read: remembers which keys were consumed so the rest can be reported.
struct Reader<'a> {
    entries: &'a [(Scalar, Node)],
    used: Vec<bool>,
    path: String,
    line: usize,
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

impl Loader {
    fn error(&mut self, path: &str, line: usize, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            path: path.to_string(),
            line,
            message: message.into(),
        });
    }

    fn reader<'a>(&mut self, node: &'a Node, path: &str) -> Option<Reader<'a>> {
        match node {
            Node::Map(entries, line) => {
                for (i, (key, _)) in entries.iter().enumerate() {
                    if entries[..i].iter().any(|(k, _)| k.text == key.text) {
                        self.error(&join(path, &key.text), key.line, "key appears more than once in this mapping");
                    }
                }
                Some(Reader { entries, used: vec![false; entries.len()], path: path.to_string(), line: *line })
            }
            Node::Scalar(s) if s.is_null() => {
                Some(Reader { entries: &[], used: Vec::new(), path: path.to_string(), line: s.line })
            }
            other => {
                self.error(path, other.line(), format!("expected a mapping, found {}", other.kind()));
                None
            }
        }
    }

    /// Report every key of the mapping that the loader did not consume.
    fn finish(&mut self, reader: Reader<'_>) {
        for (i, (key, _)) in reader.entries.iter().enumerate() {
            if !reader.used[i] {
                self.error(&join(&reader.path, &key.text), key.line, "unknown key");
            }
        }
    }

    /// Values holding `{{` are templates; they must compile. Which keys Prowlarr renders
    /// as templates is settled per key by the search flow; here every value that looks like one
    /// has to be one. Values the flows render are kept compiled ([`Loader::tpl`]); this check is
    /// for the rest, which are never rendered.
    fn check_template(&mut self, text: &str, path: &str, line: usize) {
        if text.contains("{{")
            && let Err(e) = Template::compile(text)
        {
            self.error(path, line, format!("template does not compile: {} (at byte {})", e.message, e.offset));
        }
    }

    /// Compile a value that the flows render. One that does not compile is reported and kept
    /// verbatim; the definition then has errors and is not run.
    fn make_tpl(&mut self, text: &str, path: &str, line: usize) -> Tpl {
        if !text.contains("{{") {
            return Tpl::verbatim(text);
        }
        match Tpl::compile(text) {
            Ok(t) => t,
            Err(e) => {
                self.error(path, line, format!("template does not compile: {} (at byte {})", e.message, e.offset));
                Tpl::verbatim(text)
            }
        }
    }

    /// Compile a JSON selector in place. A templated one can only be compiled once rendered, at
    /// search time; its template was compiled when it was read.
    fn compile_json_selector(&mut self, sel: &mut Sel, path: &str, line: usize) {
        if sel.text.contains("{{") {
            return;
        }
        match crate::json::Selector::new(&sel.text) {
            Ok(compiled) => sel.compiled = CompiledSel::Json(compiled),
            Err(e) => self.error(path, line, format!("JSON selector does not compile: {e}")),
        }
    }

    fn tpl(&mut self, node: &Node, path: &str) -> Option<Tpl> {
        match node {
            Node::Scalar(s) if s.is_null() => None,
            Node::Scalar(s) => Some(self.make_tpl(&s.text, path, s.line)),
            other => {
                self.error(path, other.line(), format!("expected a value, found {}", other.kind()));
                None
            }
        }
    }

    fn opt_tpl(&mut self, r: &mut Reader<'_>, key: &str) -> Option<Tpl> {
        let path = join(&r.path, key);
        r.take(key).and_then(|n| self.tpl(n, &path))
    }

    fn required_tpl(&mut self, r: &mut Reader<'_>, key: &str) -> Tpl {
        let path = join(&r.path, key);
        match r.take(key) {
            None => {
                self.error(&path, r.line, "required key is missing");
                Tpl::default()
            }
            Some(node) => match self.tpl(node, &path) {
                Some(t) => t,
                None => {
                    if matches!(node, Node::Scalar(_)) {
                        self.error(&path, node.line(), "required value is empty");
                    }
                    Tpl::default()
                }
            },
        }
    }

    fn opt_sel(&mut self, r: &mut Reader<'_>, key: &str) -> Option<Sel> {
        self.opt_tpl(r, key).map(Sel::new)
    }

    /// Read a CSS selector and compile it.
    fn opt_css(&mut self, r: &mut Reader<'_>, key: &str) -> Option<Sel> {
        let path = join(&r.path, key);
        let line = r.line_of(key);
        let mut sel = self.opt_sel(r, key)?;
        self.compile_css_selector(&mut sel, &path, line);
        Some(sel)
    }

    /// Compile a CSS selector in place; a templated one is compiled once rendered.
    fn compile_css_selector(&mut self, sel: &mut Sel, path: &str, line: usize) {
        if sel.text.contains("{{") {
            return;
        }
        match crate::css::Selector::new(&sel.text) {
            Ok(compiled) => sel.compiled = CompiledSel::Css(compiled),
            Err(e) => self.error(path, line, format!("CSS selector does not compile: {e}")),
        }
    }

    /// Compile the selector keys of a [`Selector`] as CSS (`selector`, `remove` and the `case`
    /// keys).
    fn compile_css_keys(&mut self, selector: &mut Selector, path: &str, line: usize) {
        if let Some(sel) = &mut selector.selector {
            self.compile_css_selector(sel, &join(path, "selector"), line);
        }
        let Some(more) = &mut selector.more else { return };
        if let Some(sel) = &mut more.remove {
            self.compile_css_selector(sel, &join(path, "remove"), line);
        }
        more.case_css.clear();
        for (key, _) in &more.case {
            match crate::css::Selector::new(key) {
                Ok(c) => more.case_css.push(c),
                Err(e) => {
                    self.error(&join(&join(path, "case"), key), line, format!("CSS selector does not compile: {e}"));
                    more.case_css.clear();
                    return;
                }
            }
        }
    }

    fn text(&mut self, node: &Node, path: &str) -> Option<String> {
        match node {
            Node::Scalar(s) if s.is_null() => None,
            Node::Scalar(s) => {
                self.check_template(&s.text, path, s.line);
                Some(s.text.clone())
            }
            other => {
                self.error(path, other.line(), format!("expected a value, found {}", other.kind()));
                None
            }
        }
    }

    fn opt_text(&mut self, r: &mut Reader<'_>, key: &str) -> Option<String> {
        let path = join(&r.path, key);
        r.take(key).and_then(|n| self.text(n, &path))
    }

    fn required_text(&mut self, r: &mut Reader<'_>, key: &str) -> String {
        let path = join(&r.path, key);
        match r.take(key) {
            None => {
                self.error(&path, r.line, "required key is missing");
                String::new()
            }
            Some(node) => match self.text(node, &path) {
                Some(text) => text,
                None => {
                    if matches!(node, Node::Scalar(_)) {
                        self.error(&path, node.line(), "required value is empty");
                    }
                    String::new()
                }
            },
        }
    }

    fn boolean(&mut self, r: &mut Reader<'_>, key: &str, default: bool) -> bool {
        let path = join(&r.path, key);
        let Some(node) = r.take(key) else { return default };
        match node {
            Node::Scalar(s) if s.text.eq_ignore_ascii_case("true") => true,
            Node::Scalar(s) if s.text.eq_ignore_ascii_case("false") => false,
            other => {
                self.error(&path, other.line(), "expected true or false");
                default
            }
        }
    }

    fn number<T: std::str::FromStr>(&mut self, r: &mut Reader<'_>, key: &str, what: &str) -> Option<T> {
        let path = join(&r.path, key);
        let node = r.take(key)?;
        let parsed = match node {
            Node::Scalar(s) => s.text.parse::<T>().ok(),
            _ => None,
        };
        if parsed.is_none() {
            self.error(&path, node.line(), format!("expected {what}"));
        }
        parsed
    }

    /// A list of values. A single value where a list is expected is accepted as a list of one.
    fn text_list(&mut self, node: &Node, path: &str) -> Vec<String> {
        match node {
            Node::Seq(items, _) => items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    self.text(item, &format!("{path}[{i}]"))
                        .or_else(|| matches!(item, Node::Scalar(_)).then(String::new))
                })
                .collect(),
            Node::Scalar(s) if s.is_null() => Vec::new(),
            Node::Scalar(s) => {
                self.check_template(&s.text, path, s.line);
                vec![s.text.clone()]
            }
            other => {
                self.error(path, other.line(), format!("expected a list, found {}", other.kind()));
                Vec::new()
            }
        }
    }

    fn opt_list(&mut self, r: &mut Reader<'_>, key: &str) -> Vec<String> {
        let path = join(&r.path, key);
        r.take(key).map(|n| self.text_list(n, &path)).unwrap_or_default()
    }

    /// A mapping of plain values, in source order. An empty value is kept as an empty string.
    fn pairs(&mut self, node: &Node, path: &str) -> Pairs {
        let Some(mut reader) = self.reader(node, path) else { return Vec::new() };
        let mut out = Vec::with_capacity(reader.entries.len());
        for i in 0..reader.entries.len() {
            reader.used[i] = true;
            let (key, value) = &reader.entries[i];
            match value {
                Node::Scalar(s) => {
                    self.check_template(&s.text, &join(path, &key.text), s.line);
                    out.push((key.text.clone(), if s.is_null() { String::new() } else { s.text.clone() }));
                }
                other => self.error(
                    &join(path, &key.text),
                    other.line(),
                    format!("expected a value, found {}", other.kind()),
                ),
            }
        }
        out
    }

    fn opt_pairs(&mut self, r: &mut Reader<'_>, key: &str) -> Pairs {
        let path = join(&r.path, key);
        r.take(key).map(|n| self.pairs(n, &path)).unwrap_or_default()
    }

    /// A mapping of rendered values, in source order. An empty value is kept as an empty string.
    fn tpl_pairs(&mut self, node: &Node, path: &str) -> TplPairs {
        let Some(mut reader) = self.reader(node, path) else { return Vec::new() };
        let mut out = Vec::with_capacity(reader.entries.len());
        for i in 0..reader.entries.len() {
            reader.used[i] = true;
            let (key, value) = &reader.entries[i];
            match value {
                Node::Scalar(s) if s.is_null() => out.push((key.text.clone(), Tpl::default())),
                Node::Scalar(s) => {
                    let t = self.make_tpl(&s.text, &join(path, &key.text), s.line);
                    out.push((key.text.clone(), t));
                }
                other => self.error(
                    &join(path, &key.text),
                    other.line(),
                    format!("expected a value, found {}", other.kind()),
                ),
            }
        }
        out
    }

    fn opt_tpl_pairs(&mut self, r: &mut Reader<'_>, key: &str) -> TplPairs {
        let path = join(&r.path, key);
        r.take(key).map(|n| self.tpl_pairs(n, &path)).unwrap_or_default()
    }

    /// Header maps: each header name maps to a list of values (a single value is accepted).
    fn headers(&mut self, r: &mut Reader<'_>, key: &str) -> Vec<(String, Vec<Tpl>)> {
        let path = join(&r.path, key);
        let Some(node) = r.take(key) else { return Vec::new() };
        let Some(mut reader) = self.reader(node, &path) else { return Vec::new() };
        let mut out = Vec::new();
        for i in 0..reader.entries.len() {
            reader.used[i] = true;
            let (name, value) = &reader.entries[i];
            let vpath = join(&path, &name.text);
            let values = match value {
                Node::Seq(items, _) => items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| self.tpl(item, &format!("{vpath}[{i}]")).unwrap_or_default())
                    .collect(),
                Node::Scalar(s) if s.is_null() => Vec::new(),
                Node::Scalar(s) => vec![self.make_tpl(&s.text, &vpath, s.line)],
                other => {
                    self.error(&vpath, other.line(), format!("expected a list, found {}", other.kind()));
                    Vec::new()
                }
            };
            out.push((name.text.clone(), values));
        }
        out
    }

    fn items<'a>(&mut self, r: &mut Reader<'a>, key: &str) -> Vec<(&'a Node, String)> {
        let path = join(&r.path, key);
        match r.take(key) {
            None => Vec::new(),
            Some(Node::Seq(items, _)) => items.iter().enumerate().map(|(i, n)| (n, format!("{path}[{i}]"))).collect(),
            Some(Node::Scalar(s)) if s.is_null() => Vec::new(),
            Some(other) => {
                self.error(&path, other.line(), format!("expected a list, found {}", other.kind()));
                Vec::new()
            }
        }
    }

    fn definition(&mut self, root: &Node) -> Option<Definition> {
        let mut r = self.reader(root, "")?;
        let mut def = Definition {
            id: self.required_text(&mut r, "id"),
            replaces: self.opt_list(&mut r, "replaces"),
            name: self.required_text(&mut r, "name"),
            description: self.required_text(&mut r, "description"),
            language: self.required_text(&mut r, "language"),
            ..Definition::default()
        };
        let privacy = self.required_text(&mut r, "type");
        def.privacy = match privacy.as_str() {
            "public" => Some(Privacy::Public),
            "semi-private" => Some(Privacy::SemiPrivate),
            "private" => Some(Privacy::Private),
            "" => None,
            other => {
                self.error("type", r.line, format!("`{other}` is not one of public, semi-private, private"));
                None
            }
        };
        def.encoding = self.required_text(&mut r, "encoding");
        def.follow_redirect = self.boolean(&mut r, "followredirect", false);
        def.test_link_torrent = self.boolean(&mut r, "testlinktorrent", true);
        def.request_delay = self.number::<f64>(&mut r, "requestDelay", "a number of seconds");
        if def.request_delay.is_some_and(|d| !d.is_finite() || d < 0.0) {
            self.error("requestDelay", r.line, "must be zero or more seconds");
        }
        match r.take("links") {
            None => self.error("links", r.line, "required key is missing"),
            Some(node) => {
                def.links = self.text_list(node, "links");
                if def.links.is_empty() {
                    self.error("links", node.line(), "at least one link is required");
                }
            }
        }
        def.legacy_links = self.opt_list(&mut r, "legacylinks");
        def.certificates = self.opt_list(&mut r, "certificates");
        match r.take("caps") {
            None => self.error("caps", r.line, "required key is missing"),
            Some(node) => def.caps = self.caps(node),
        }
        def.settings = r.take("settings").map(|node| self.settings(node));
        def.login = r.take("login").and_then(|node| self.login(node));
        match r.take("search") {
            None => self.error("search", r.line, "required key is missing"),
            Some(node) => def.search = self.search(node),
        }
        def.download = r.take("download").and_then(|node| self.download(node));
        self.finish(r);
        Some(def)
    }

    fn caps(&mut self, node: &Node) -> Caps {
        let Some(mut r) = self.reader(node, "caps") else { return Caps::default() };
        let mut caps = Caps { categories: self.opt_pairs(&mut r, "categories"), ..Caps::default() };
        for (id, name) in &caps.categories {
            if crate::categories::standard_id(name).is_none() {
                self.error(
                    &join("caps.categories", id),
                    r.line_of("categories"),
                    format!("`{name}` is not a standard category"),
                );
            }
        }
        for (item, path) in self.items(&mut r, "categorymappings") {
            let Some(mut m) = self.reader(item, &path) else { continue };
            let mapping = CategoryMapping {
                id: self.required_text(&mut m, "id"),
                cat: self.required_text(&mut m, "cat"),
                desc: self.opt_text(&mut m, "desc"),
                default: self.boolean(&mut m, "default", false),
            };
            if !mapping.cat.is_empty() && crate::categories::standard_id(&mapping.cat).is_none() {
                self.error(
                    &join(&path, "cat"),
                    m.line_of("cat"),
                    format!("`{}` is not a standard category", mapping.cat),
                );
            }
            self.finish(m);
            caps.category_mappings.push(mapping);
        }
        match r.take("modes") {
            None => self.error("caps.modes", r.line, "required key is missing"),
            Some(node) => {
                if let Some(mut m) = self.reader(node, "caps.modes") {
                    let mut mode = |loader: &mut Loader, key: &str| {
                        let path = join("caps.modes", key);
                        m.take(key).map(|n| loader.text_list(n, &path))
                    };
                    caps.modes = Modes {
                        search: mode(self, "search"),
                        tv_search: mode(self, "tv-search"),
                        movie_search: mode(self, "movie-search"),
                        music_search: mode(self, "music-search"),
                        book_search: mode(self, "book-search"),
                    };
                    if caps.modes.search.is_none() {
                        self.error("caps.modes.search", m.line, "required key is missing");
                    }
                    self.finish(m);
                }
            }
        }
        caps.allow_raw_search = self.boolean(&mut r, "allowrawsearch", false);
        caps.allow_tv_search_imdb = self.boolean(&mut r, "allowtvsearchimdb", false);
        if caps.categories.is_empty() && caps.category_mappings.is_empty() {
            self.error("caps", r.line, "neither `categories` nor `categorymappings` maps any category");
        }
        self.finish(r);
        caps
    }

    fn settings(&mut self, node: &Node) -> Vec<Setting> {
        let items: Vec<(&Node, String)> = match node {
            Node::Seq(items, _) => items.iter().enumerate().map(|(i, n)| (n, format!("settings[{i}]"))).collect(),
            Node::Scalar(s) if s.is_null() => Vec::new(),
            other => {
                self.error("settings", other.line(), format!("expected a list, found {}", other.kind()));
                Vec::new()
            }
        };
        let mut out = Vec::new();
        for (item, path) in items {
            let Some(mut r) = self.reader(item, &path) else { continue };
            let setting = Setting {
                name: self.required_text(&mut r, "name"),
                kind: self.required_text(&mut r, "type"),
                label: self.opt_text(&mut r, "label"),
                default: self.opt_text(&mut r, "default"),
                options: self.opt_pairs(&mut r, "options"),
                defaults: self.opt_list(&mut r, "defaults"),
            };
            self.finish(r);
            out.push(setting);
        }
        out
    }

    fn filters(&mut self, r: &mut Reader<'_>, key: &str) -> Vec<Filter> {
        let mut out = Vec::new();
        for (item, path) in self.items(r, key) {
            let Some(mut f) = self.reader(item, &path) else { continue };
            let name = self.required_text(&mut f, "name");
            let args_path = join(&path, "args");
            let args = f.take("args").map(|n| self.text_list(n, &args_path)).unwrap_or_default();
            let compiled = match crate::filter::Filter::compile(&name, &args) {
                Err(e) => {
                    self.error(&args_path, item.line(), e.to_string());
                    None
                }
                Ok(compiled) => {
                    let in_rows = r.path == "search.rows";
                    if compiled.is_row_filter() && !in_rows {
                        self.error(
                            &path,
                            item.line(),
                            format!("`{name}` filters rows and is only allowed in search.rows.filters"),
                        );
                    } else if in_rows
                        && key == "filters"
                        && !compiled.is_row_filter()
                        && !matches!(compiled, crate::filter::Filter::Dump)
                    {
                        self.error(&path, item.line(), format!("`{name}` is not a row filter; search.rows.filters takes only `andmatch` and the dump filters"));
                    }
                    Some(compiled)
                }
            };
            self.finish(f);
            out.push(Filter { name, args, compiled });
        }
        out
    }

    /// Read the selector keys out of `r`, leaving any other keys for the caller.
    fn selector_keys(&mut self, r: &mut Reader<'_>) -> Selector {
        let selector = self.opt_sel(r, "selector");
        let attribute = self.opt_text(r, "attribute");
        let optional = self.boolean(r, "optional", false);
        let more = SelectorMore {
            default: self.opt_tpl(r, "default"),
            case: self.opt_tpl_pairs(r, "case"),
            case_css: Vec::new(),
            remove: self.opt_sel(r, "remove"),
        };
        let more = (more != SelectorMore::default()).then(|| Box::new(more));
        Selector {
            selector,
            attribute,
            optional,
            text: self.opt_tpl(r, "text"),
            filters: self.filters(r, "filters"),
            more,
        }
    }

    fn selector(&mut self, node: &Node, path: &str) -> Option<Selector> {
        let mut r = self.reader(node, path)?;
        let selector = self.selector_keys(&mut r);
        self.finish(r);
        Some(selector)
    }

    fn selector_map(&mut self, r: &mut Reader<'_>, key: &str) -> Vec<(String, Selector)> {
        let path = join(&r.path, key);
        let Some(node) = r.take(key) else { return Vec::new() };
        let Some(mut m) = self.reader(node, &path) else { return Vec::new() };
        let mut out = Vec::new();
        for i in 0..m.entries.len() {
            m.used[i] = true;
            let (name, value) = &m.entries[i];
            if let Some(selector) = self.selector(value, &join(&path, &name.text)) {
                out.push((name.text.clone(), selector));
            }
        }
        out
    }

    fn error_checks(&mut self, r: &mut Reader<'_>, key: &str) -> Vec<ErrorCheck> {
        let mut out = Vec::new();
        for (item, path) in self.items(r, key) {
            let Some(mut e) = self.reader(item, &path) else { continue };
            let line = e.line_of("selector");
            let mut check = ErrorCheck {
                path: self.opt_tpl(&mut e, "path"),
                selector: self.opt_css(&mut e, "selector").unwrap_or_default(),
                message: e.take("message").and_then(|n| self.selector(n, &join(&path, "message"))),
            };
            if check.selector.text.is_empty() {
                self.error(&join(&path, "selector"), line, "required key is missing");
            }
            if let Some(m) = &mut check.message {
                self.compile_css_keys(m, &join(&path, "message"), line);
            }
            self.finish(e);
            out.push(check);
        }
        out
    }

    fn login(&mut self, node: &Node) -> Option<Login> {
        let mut r = self.reader(node, "login")?;
        let mut login = Login {
            method: self.opt_text(&mut r, "method"),
            cookies: self.opt_list(&mut r, "cookies"),
            path: self.opt_tpl(&mut r, "path"),
            submit_path: self.opt_tpl(&mut r, "submitpath"),
            form: self.opt_css(&mut r, "form"),
            inputs: self.opt_tpl_pairs(&mut r, "inputs"),
            selectors: self.boolean(&mut r, "selectors", false),
            selector_inputs: self.selector_map(&mut r, "selectorinputs"),
            get_selector_inputs: self.selector_map(&mut r, "getselectorinputs"),
            error: self.error_checks(&mut r, "error"),
            headers: self.headers(&mut r, "headers"),
            ..Login::default()
        };
        match login.method.as_deref() {
            Some("post" | "get" | "form" | "cookie") => {}
            Some(other) => {
                self.error("login.method", r.line, format!("`{other}` is not one of post, get, form, cookie"))
            }
            // A login block without a method logs in as `form` does (observed 2026-12-04, `cargo
            // xtask login`, `nomethod-closed`: the login page, then its form's action with the
            // form's fields; upstream on postman).
            None => login.method = Some("form".into()),
        }
        let line = r.line;
        for (name, sel) in login.selector_inputs.iter_mut().chain(login.get_selector_inputs.iter_mut()) {
            let path = format!("login.selectorinputs.{name}");
            self.compile_css_keys(sel, &path, line);
        }
        if let Some(node) = r.take("captcha")
            && let Some(mut c) = self.reader(node, "login.captcha")
        {
            login.captcha = Some(Captcha {
                kind: self.required_text(&mut c, "type"),
                selector: self.required_text(&mut c, "selector"),
                input: self.required_text(&mut c, "input"),
            });
            self.finish(c);
        }
        if let Some(node) = r.take("test")
            && let Some(mut t) = self.reader(node, "login.test")
        {
            login.test =
                Some(PageTest { path: self.required_text(&mut t, "path"), selector: self.opt_css(&mut t, "selector") });
            self.finish(t);
        }
        self.finish(r);
        Some(login)
    }

    fn search(&mut self, node: &Node) -> Search {
        let Some(mut r) = self.reader(node, "search") else { return Search::default() };
        let mut search = Search::default();
        // The old single-path form: `path:` directly under `search`.
        if let Some(path) = self.opt_tpl(&mut r, "path") {
            search.paths.push(SearchPath { path, inherit_inputs: true, ..SearchPath::default() });
        }
        for (item, path) in self.items(&mut r, "paths") {
            let Some(mut p) = self.reader(item, &path) else { continue };
            let mut sp = SearchPath {
                path: self.required_tpl(&mut p, "path"),
                method: self.opt_text(&mut p, "method"),
                follow_redirect: self.boolean(&mut p, "followredirect", false),
                categories: self.opt_list(&mut p, "categories"),
                inputs: self.opt_tpl_pairs(&mut p, "inputs"),
                inherit_inputs: self.boolean(&mut p, "inheritinputs", true),
                query_separator: self.opt_text(&mut p, "queryseparator"),
                ..SearchPath::default()
            };
            if let Some(node) = p.take("response") {
                let response_path = join(&path, "response");
                if let Some(mut resp) = self.reader(node, &response_path) {
                    let kind = self.required_text(&mut resp, "type");
                    sp.response = match kind.as_str() {
                        "json" => ResponseKind::Json,
                        "xml" => ResponseKind::Xml,
                        "html" => ResponseKind::Html,
                        other => {
                            if !other.is_empty() {
                                self.error(
                                    &join(&response_path, "type"),
                                    resp.line,
                                    format!("`{other}` is not one of json, xml, html"),
                                );
                            }
                            ResponseKind::Html
                        }
                    };
                    sp.no_results_message = self.opt_text(&mut resp, "noResultsMessage");
                    self.finish(resp);
                }
            }
            self.finish(p);
            search.paths.push(sp);
        }
        if search.paths.is_empty() {
            self.error("search.paths", r.line, "at least one search path is required");
        }
        let json = search.paths.iter().all(|p| p.response == ResponseKind::Json) && !search.paths.is_empty();
        search.allow_empty_inputs = self.boolean(&mut r, "allowEmptyInputs", false);
        search.inputs = self.opt_tpl_pairs(&mut r, "inputs");
        search.headers = self.headers(&mut r, "headers");
        search.keywords_filters = self.filters(&mut r, "keywordsfilters");
        search.error = self.error_checks(&mut r, "error");
        search.preprocessing_filters = self.filters(&mut r, "preprocessingfilters");

        match r.take("rows") {
            None => self.error("search.rows", r.line, "required key is missing"),
            Some(node) => {
                if let Some(mut rows) = self.reader(node, "search.rows") {
                    search.rows = Rows {
                        selector: self.opt_sel(&mut rows, "selector"),
                        attribute: self.opt_sel(&mut rows, "attribute"),
                        filters: self.filters(&mut rows, "filters"),
                        after: self.number::<u32>(&mut rows, "after", "a whole number of rows"),
                        date_headers: rows
                            .take("dateheaders")
                            .and_then(|n| self.selector(n, "search.rows.dateheaders")),
                        multiple: self.boolean(&mut rows, "multiple", false),
                        missing_attribute_equals_no_results: self.boolean(
                            &mut rows,
                            "missingAttributeEqualsNoResults",
                            false,
                        ),
                        count: rows.take("count").and_then(|n| self.selector(n, "search.rows.count")),
                    };
                    if search.rows.selector.is_none() {
                        self.error("search.rows.selector", rows.line, "required key is missing");
                    }
                    if !json {
                        let (line_s, line_c) = (rows.line_of("selector"), rows.line_of("count"));
                        if let Some(sel) = &mut search.rows.selector {
                            self.compile_css_selector(sel, "search.rows.selector", line_s);
                        }
                        if let Some(c) = &mut search.rows.count {
                            self.compile_css_keys(c, "search.rows.count", line_c);
                        }
                        if let Some(d) = &mut search.rows.date_headers {
                            let line = rows.line_of("dateheaders");
                            self.compile_css_keys(d, "search.rows.dateheaders", line);
                        }
                    }
                    if json {
                        let (line_s, line_a, line_c) =
                            (rows.line_of("selector"), rows.line_of("attribute"), rows.line_of("count"));
                        let mut rows_sel = search.rows.selector.take();
                        let mut attr = search.rows.attribute.take();
                        let mut count = search.rows.count.as_mut().and_then(|c| c.selector.take());
                        for (key, sel, line) in [
                            ("selector", &mut rows_sel, line_s),
                            ("attribute", &mut attr, line_a),
                            ("count", &mut count, line_c),
                        ] {
                            if let Some(sel) = sel {
                                self.compile_json_selector(sel, &join("search.rows", key), line);
                            }
                        }
                        search.rows.selector = rows_sel;
                        search.rows.attribute = attr;
                        if let Some(c) = search.rows.count.as_mut() {
                            c.selector = count;
                        }
                    }
                    self.finish(rows);
                }
            }
        }

        match r.take("fields") {
            None => self.error("search.fields", r.line, "required key is missing"),
            Some(node) => {
                if let Some(mut fields) = self.reader(node, "search.fields") {
                    for i in 0..fields.entries.len() {
                        fields.used[i] = true;
                        let (key, value) = &fields.entries[i];
                        let path = join("search.fields", &key.text);
                        let mut parts = key.text.split('|');
                        let name = parts.next().unwrap_or_default().to_string();
                        let modifiers: Vec<String> = parts.map(str::to_string).collect();
                        self.check_field_name(&name, &modifiers, &path, key.line);
                        if let Some(mut selector) = self.selector(value, &path) {
                            if json && let Some(sel) = &mut selector.selector {
                                self.compile_json_selector(sel, &join(&path, "selector"), value.line());
                            } else if !json {
                                self.compile_css_keys(&mut selector, &path, value.line());
                            }
                            search.fields.push(Field { name, modifiers, selector });
                        }
                    }
                    for required in ["title", "size", "seeders"] {
                        if !search.fields.iter().any(|f| f.name == required) {
                            self.error(&join("search.fields", required), fields.line, "required field is missing");
                        }
                    }
                }
            }
        }
        self.finish(r);
        search
    }

    /// Field names are either a known result field, a known field with a `_suffix` (a working
    /// variable), or anything starting with an underscore.
    fn check_field_name(&mut self, name: &str, modifiers: &[String], path: &str, line: usize) {
        let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let known = FIELD_NAMES.iter().any(|known| {
            name == *known || name.strip_prefix(known).is_some_and(|rest| rest.starts_with('_') && ident(rest))
        });
        if !(known || (name.starts_with('_') && (name.len() == 1 || ident(name)))) {
            self.error(path, line, "not a known result field and not a working variable (those start with `_` or extend a known name with `_suffix`)");
        }
        for modifier in modifiers {
            let allowed = match modifier.as_str() {
                "append" => matches!(name, "category" | "categorydesc" | "title" | "description"),
                "noappend" => matches!(name, "category" | "categorydesc"),
                _ => false,
            };
            if !allowed {
                self.error(path, line, format!("modifier `{modifier}` is not allowed on this field"));
            }
        }
    }

    fn download_selector(&mut self, node: &Node, path: &str) -> Option<DownloadSelector> {
        let mut r = self.reader(node, path)?;
        let selector = DownloadSelector {
            selector: self.opt_css(&mut r, "selector"),
            attribute: self.opt_text(&mut r, "attribute"),
            use_before_response: self.boolean(&mut r, "usebeforeresponse", false),
            filters: self.filters(&mut r, "filters"),
        };
        self.finish(r);
        Some(selector)
    }

    fn download(&mut self, node: &Node) -> Option<Download> {
        let mut r = self.reader(node, "download")?;
        let mut download = Download {
            method: self.opt_text(&mut r, "method"),
            headers: self.headers(&mut r, "headers"),
            ..Download::default()
        };
        if let Some(node) = r.take("before")
            && let Some(mut b) = self.reader(node, "download.before")
        {
            download.before = Some(Before {
                path: self.opt_tpl(&mut b, "path"),
                path_selector: b
                    .take("pathselector")
                    .and_then(|n| self.download_selector(n, "download.before.pathselector")),
                method: self.opt_text(&mut b, "method"),
                inputs: self.opt_tpl_pairs(&mut b, "inputs"),
                query_separator: self.opt_text(&mut b, "queryseparator"),
            });
            self.finish(b);
        }
        for (item, path) in self.items(&mut r, "selectors") {
            if let Some(selector) = self.download_selector(item, &path) {
                download.selectors.push(selector);
            }
        }
        if let Some(node) = r.take("infohash")
            && let Some(mut h) = self.reader(node, "download.infohash")
        {
            download.infohash = Some(InfoHash {
                hash: h.take("hash").and_then(|n| self.download_selector(n, "download.infohash.hash")),
                title: h.take("title").and_then(|n| self.download_selector(n, "download.infohash.title")),
                use_before_response: self.boolean(&mut h, "usebeforeresponse", false),
            });
            self.finish(h);
        }
        self.finish(r);
        Some(download)
    }
}

impl<'a> Reader<'a> {
    /// The line of `key`, or of the mapping if the key is absent.
    fn line_of(&self, key: &str) -> usize {
        self.entries.iter().find(|(k, _)| k.text == key).map_or(self.line, |(k, _)| k.line)
    }

    /// The value of `key`, marking it as consumed. With duplicate keys the first one wins (the
    /// duplicate is reported when the mapping is opened).
    fn take(&mut self, key: &str) -> Option<&'a Node> {
        let index = self.entries.iter().position(|(k, _)| k.text == key)?;
        for (i, (k, _)) in self.entries.iter().enumerate() {
            if k.text == key {
                self.used[i] = true;
            }
        }
        Some(&self.entries[index].1)
    }
}
