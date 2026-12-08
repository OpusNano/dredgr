//! Templates: the Go-template-like subset that definitions use.
//!
//! The subset is exactly what the corpus and the format reference use: text with `{{ }}` actions
//! holding variables, `if`/`else`/`end` (the `else` required), `range` (with or without `$i, $e :=`), and the functions
//! `and`, `or`, `eq`, `ne`, `join` and `re_replace`, with optional round brackets for grouping.
//! Anything else is a compile error, never a guess.
//!
//! A template is parsed once into a small tree; rendering walks the tree against a [`Context`]
//! that the caller provides, so no variable map is built per render.
//!
//! Semantics that are this module's best reading of the format reference and still need
//! confirming against Prowlarr with the probe definitions in `rig/defs/` are marked
//! **Probe**:
//!
//! - A value is null, a string, or a list. Missing variables are null. Null renders as nothing.
//! - Truth (**Probe**): null, the empty string and the empty list are false; anything else is
//!   true, including `"False"` and `" "`.
//! - `eq`/`ne` compare strings exactly; null equals only null (**Probe**: whether null equals
//!   `""`).
//! - `or` returns its first true argument, else its last; `and` its first false argument, else its
//!   last (Go's rule, which the reference cites).
//! - String literals are double-quoted and taken verbatim: a backslash is an ordinary character
//!   (the corpus writes `"\s+"` and `"\d"`, which Go would reject) (**Probe**).
//! - Names may contain `-` (`.Config.cat-id`), which Go would reject.

use std::borrow::Cow;
use std::fmt;

use crate::regex::{Regex, Replacement};

/// Query variables a template may name after `.Query.`. The `Is*Search`/`Is*Query` family and
/// `Series`/`Movie` are documented but always null in Prowlarr; they are accepted and the caller
/// is expected to return null for them.
pub const QUERY_VARIABLES: &[&str] = &[
    "Type",
    "Q",
    "Series",
    "Ep",
    "Season",
    "Movie",
    "Year",
    "Limit",
    "Offset",
    "Extended",
    "Categories",
    "APIKey",
    "TVDBID",
    "TVRageID",
    "IMDBID",
    "IMDBIDShort",
    "TMDBID",
    "TVMazeID",
    "TraktID",
    "DoubanID",
    "Genre",
    "Album",
    "Artist",
    "Label",
    "Track",
    "Episode",
    "Author",
    "Title",
    "Publisher",
    "Keywords",
    "IsBookSearch",
    "IsDoubanQuery",
    "IsGenreQuery",
    "IsIdSearch",
    "IsImdbQuery",
    "IsMovieSearch",
    "IsMusicSearch",
    "IsRssSearch",
    "IsSearch",
    "IsTVRageQuery",
    "IsTVSearch",
    "IsTmdbQuery",
    "IsTraktQuery",
    "IsTvdbQuery",
    "IsTvmazeQuery",
];

/// Parts of `.DownloadUri` a template may name (besides `.DownloadUri.Query.<key>`).
pub const DOWNLOAD_URI_PARTS: &[&str] = &["AbsoluteUri", "AbsolutePath", "Scheme", "Host", "Port", "PathAndQuery"];

/// A variable reference, resolved at compile time to what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Var {
    /// `.Config.<name>`: a setting of the indexer, or `sitelink`.
    Config(Box<str>),
    /// `.Result.<name>`: a field evaluated earlier for the current row.
    Result(Box<str>),
    /// `.Query.<name>`, one of [`QUERY_VARIABLES`].
    Query(&'static str),
    /// `.Keywords`: the keywords after `keywordsfilters`.
    Keywords,
    /// `.Categories`: the tracker categories the query maps to (a list).
    Categories,
    /// `.True`: the string `True`.
    True,
    /// `.False`: null.
    False,
    /// `.Today.Year`.
    TodayYear,
    /// `.DownloadUri.<part>`, one of [`DOWNLOAD_URI_PARTS`].
    DownloadUri(&'static str),
    /// `.DownloadUri.Query.<key>`.
    DownloadUriQuery(Box<str>),
}

/// What a variable evaluates to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Null,
    Str(Cow<'a, str>),
    List(Cow<'a, [String]>),
}

impl Value<'_> {
    pub fn is_true(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Str(s) => !s.is_empty(),
            Value::List(l) => !l.is_empty(),
        }
    }
}

/// Where variables come from. A variable that cannot be read fails the render (Prowlarr fails
/// the search when a field reads `.Result.<name>` of a field that has not been evaluated yet).
pub trait Context {
    fn var(&self, var: &Var) -> Result<Value<'_>, RenderError>;
}

/// A compile error with the byte offset in the template text where it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateError {
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "template error at offset {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for TemplateError {}

/// A rendering failure: a variable that cannot be read, `join` of null, or a regex that gave up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderError(pub String);

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

#[derive(Clone, Debug)]
pub struct Template {
    /// Rendered lazily, as Prowlarr does: a variable is read only where the render reaches it,
    /// so one that cannot be read fails the render in an `if`'s condition or the branch taken,
    /// and not in the branch not taken (`dredgrprobefwd`, `-then`, `-else` and `-cond`).
    nodes: Box<[Node]>,
}

#[derive(Clone, Debug)]
enum Node {
    Text(Box<str>),
    Print(Expr),
    /// Both branches in one block: `then` is `branches[..split]`, `otherwise` the rest.
    If {
        cond: Expr,
        branches: Box<[Node]>,
        split: u32,
    },
    Range {
        list: Var,
        body: Box<[Node]>,
    },
}

/// `repr(u8)`: a tag byte of its own. Without it rustc stores the tag in `Var`'s spare tag
/// values (24 bytes instead of 32) and every match on `Expr` has to decode it.
#[derive(Clone, Debug)]
#[repr(u8)]
enum Expr {
    Var(Var),
    /// `.` inside `range`: the current element.
    Dot,
    /// `$name` declared by `range $i, $e :=`.
    Local(Local),
    Str(Box<str>),
    And(Box<[Expr]>),
    Or(Box<[Expr]>),
    Eq(Box<Expr>, Box<Expr>),
    Ne(Box<Expr>, Box<Expr>),
    /// The list and the separator.
    Join(Box<(Expr, Box<str>)>),
    ReReplace(Box<Expr>, Box<(Regex, Replacement)>),
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Expr>() == 32);

/// The deepest bracket nesting an action may have. Parsing, evaluating and dropping an expression
/// recurse once per level, and definitions are downloaded input; no upstream definition nests
/// more than four.
pub const MAX_BRACKETS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Local {
    Index,
    Element,
}

impl Template {
    /// Compile `text`. Text without `{{` compiles to a single literal and renders without work.
    pub fn compile(text: &str) -> Result<Template, TemplateError> {
        let tokens = lex(text)?;
        let mut parser = Parser { tokens, pos: 0, range: None, in_if: false };
        let (nodes, end) = parser.block()?;
        if let Some((offset, kw)) = end {
            return Err(TemplateError { offset, message: format!("`{kw}` without a matching `if` or `range`") });
        }
        Ok(Template { nodes: nodes.into_boxed_slice() })
    }

    /// A template that renders `text` unchanged, whatever it contains.
    pub fn verbatim(text: &str) -> Template {
        Template { nodes: if text.is_empty() { Box::default() } else { Box::new([Node::Text(text.into())]) } }
    }

    /// True when the template contains no actions, so its output is fixed.
    pub fn is_literal(&self) -> bool {
        self.nodes.iter().all(|n| matches!(n, Node::Text(_)))
    }

    /// The fixed output of a template without actions.
    pub fn literal(&self) -> Option<&str> {
        match &*self.nodes {
            [] => Some(""),
            [Node::Text(t)] => Some(t),
            _ => None,
        }
    }

    pub fn render(&self, ctx: &dyn Context) -> Result<String, RenderError> {
        let mut out = String::new();
        self.render_into(ctx, &mut out)?;
        Ok(out)
    }

    /// Render into an existing buffer.
    pub fn render_into(&self, ctx: &dyn Context, out: &mut String) -> Result<(), RenderError> {
        render_nodes(&self.nodes, ctx, None, out, push_plain)
    }

    /// Render into an existing buffer, writing the output of every action through `print`
    /// (text outside actions is written as it is): a search path encodes what its actions print.
    pub fn render_printing(&self, ctx: &dyn Context, out: &mut String, print: Printer) -> Result<(), RenderError> {
        render_nodes(&self.nodes, ctx, None, out, print)
    }
}

/// Writes what an action prints into the output.
pub type Printer = fn(&str, &mut String);

fn push_plain(s: &str, out: &mut String) {
    out.push_str(s);
}

/// The current `range` iteration: index and element.
#[derive(Clone, Copy)]
struct Frame<'a> {
    index: usize,
    element: &'a str,
}

fn render_nodes<P: Fn(&str, &mut String) + Copy>(
    nodes: &[Node],
    ctx: &dyn Context,
    frame: Option<Frame<'_>>,
    out: &mut String,
    print: P,
) -> Result<(), RenderError> {
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Print(e) => match eval(e, ctx, frame)? {
                Value::Null => {}
                Value::Str(s) => print(&s, out),
                Value::List(_) => unreachable!("lists are not printable; rejected at compile time"),
            },
            Node::If { cond, branches, split } => {
                let (then, otherwise) = branches.split_at(*split as usize);
                let branch = if eval(cond, ctx, frame)?.is_true() { then } else { otherwise };
                render_nodes(branch, ctx, frame, out, print)?;
            }
            Node::Range { list, body, .. } => match ctx.var(list)? {
                Value::List(items) => {
                    for (index, element) in items.iter().enumerate() {
                        render_nodes(body, ctx, Some(Frame { index, element }), out, print)?;
                    }
                }
                // A single string ranges as one element; null as none (**Probe**).
                Value::Str(s) => render_nodes(body, ctx, Some(Frame { index: 0, element: &s }), out, print)?,
                Value::Null => {}
            },
        }
    }
    Ok(())
}

fn eval<'a>(e: &'a Expr, ctx: &'a dyn Context, frame: Option<Frame<'a>>) -> Result<Value<'a>, RenderError> {
    Ok(match e {
        Expr::Var(v) => ctx.var(v)?,
        Expr::Dot | Expr::Local(Local::Element) => {
            Value::Str(Cow::Borrowed(frame.expect("`.` and locals only compile inside range").element))
        }
        Expr::Local(Local::Index) => {
            Value::Str(Cow::Owned(frame.expect("locals only compile inside range").index.to_string()))
        }
        Expr::Str(s) => Value::Str(Cow::Borrowed(s)),
        Expr::And(args) => {
            let mut last = Value::Null;
            for a in args {
                last = eval(a, ctx, frame)?;
                if !last.is_true() {
                    break;
                }
            }
            last
        }
        Expr::Or(args) => {
            let mut last = Value::Null;
            for a in args {
                last = eval(a, ctx, frame)?;
                if last.is_true() {
                    break;
                }
            }
            last
        }
        Expr::Eq(a, b) => truth(equal(&eval(a, ctx, frame)?, &eval(b, ctx, frame)?)),
        Expr::Ne(a, b) => truth(!equal(&eval(a, ctx, frame)?, &eval(b, ctx, frame)?)),
        // Prowlarr fails the render on `join` of null (observed 2026-11-11: an add-time test
        // search with `join .Query.Categories` and no categories logs .NET's
        // `ArgumentNullException` from `String.Join`). **Probe**: `join` of a string.
        Expr::Join(j) => match eval(&j.0, ctx, frame)? {
            Value::List(items) => Value::Str(Cow::Owned(items.join(&j.1))),
            Value::Null => return Err(RenderError("`join` of a null value".into())),
            other => other,
        },
        Expr::ReReplace(a, re) => {
            let (regex, replacement) = &**re;
            match eval(a, ctx, frame)? {
                Value::Str(s) => {
                    let replaced =
                        regex.replace_all(&s, replacement).map_err(|e| RenderError(e.to_string()))?.into_owned();
                    Value::Str(Cow::Owned(replaced))
                }
                // re_replace of null is null (**Probe**).
                other => other,
            }
        }
    })
}

fn truth(b: bool) -> Value<'static> {
    if b { Value::Str(Cow::Borrowed("True")) } else { Value::Null }
}

fn equal(a: &Value<'_>, b: &Value<'_>) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::List(x), Value::List(y)) => x == y,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Text(String),
    /// The words of one action, each with its byte offset.
    Action(Vec<(Word, usize)>, usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Word {
    /// `.Something.Else` or `.`
    Field(String),
    /// `$name`
    Dollar(String),
    Ident(String),
    Str(String),
    Open,
    Close,
    Comma,
    Assign,
}

fn err<T>(offset: usize, message: impl Into<String>) -> Result<T, TemplateError> {
    Err(TemplateError { offset, message: message.into() })
}

fn lex(text: &str) -> Result<Vec<Tok>, TemplateError> {
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let Some(rel) = text[pos..].find("{{") else {
            tokens.push(Tok::Text(text[pos..].to_string()));
            break;
        };
        if rel > 0 {
            tokens.push(Tok::Text(text[pos..pos + rel].to_string()));
        }
        let start = pos + rel;
        let body_start = start + 2;
        let Some(close) = text[body_start..].find("}}") else { return err(start, "`{{` without `}}`") };
        let body_end = body_start + close;
        let body = &text[body_start..body_end];
        if body.starts_with('-') || body.ends_with('-') {
            return err(start, "trim markers `{{-` and `-}}` are not supported");
        }
        tokens.push(Tok::Action(lex_action(body, body_start)?, start));
        pos = body_end + 2;
    }
    Ok(tokens)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn lex_action(body: &str, base: usize) -> Result<Vec<(Word, usize)>, TemplateError> {
    let mut words = Vec::new();
    let mut chars = body.char_indices().peekable();
    while let Some(&(i, c)) = chars.peek() {
        let at = base + i;
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '(' | ')' | ',' => {
                chars.next();
                words.push((
                    match c {
                        '(' => Word::Open,
                        ')' => Word::Close,
                        _ => Word::Comma,
                    },
                    at,
                ));
            }
            ':' => {
                chars.next();
                if chars.next_if(|&(_, c)| c == '=').is_none() {
                    return err(at, "expected `:=`");
                }
                words.push((Word::Assign, at));
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None => return err(at, "unterminated string"),
                        Some((_, '"')) => break,
                        Some((_, ch)) => s.push(ch),
                    }
                }
                words.push((Word::Str(s), at));
            }
            '.' | '$' => {
                chars.next();
                let mut s = String::new();
                while let Some((_, ch)) = chars.next_if(|&(_, ch)| is_name_char(ch) || (c == '.' && ch == '.')) {
                    s.push(ch);
                }
                words.push((if c == '.' { Word::Field(s) } else { Word::Dollar(s) }, at));
            }
            c if c.is_ascii_alphabetic() => {
                let mut s = String::new();
                while let Some((_, ch)) = chars.next_if(|&(_, ch)| ch.is_ascii_alphanumeric() || ch == '_') {
                    s.push(ch);
                }
                words.push((Word::Ident(s), at));
            }
            other => return err(at, format!("unexpected `{other}` in action")),
        }
    }
    Ok(words)
}

/// The nodes of a block and, if a keyword ended it, the keyword's offset and name.
type Block = (Vec<Node>, Option<(usize, &'static str)>);

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
    /// Names declared by the enclosing `range`, if inside one.
    range: Option<(Option<String>, Option<String>)>,
    /// Inside an `if`.
    in_if: bool,
}

impl Parser {
    /// Parse nodes until `else`, `end` or the end of input. Returns the nodes and, if a keyword
    /// stopped the block, its offset and name.
    fn block(&mut self) -> Result<Block, TemplateError> {
        let mut nodes = Vec::new();
        while self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            match tok {
                Tok::Text(t) => nodes.push(Node::Text(t.into())),
                Tok::Action(words, at) => {
                    let Some((first, _)) = words.first() else { return err(at, "empty action") };
                    match first {
                        Word::Ident(k) if k == "end" || k == "else" => {
                            if words.len() != 1 {
                                return err(at, format!("`{k}` takes no arguments"));
                            }
                            return Ok((nodes, Some((at, if k == "end" { "end" } else { "else" }))));
                        }
                        Word::Ident(k) if k == "if" => nodes.push(self.if_node(&words[1..], at)?),
                        Word::Ident(k) if k == "range" => nodes.push(self.range_node(&words[1..], at)?),
                        _ => {
                            let expr = self.pipeline(&words, at)?;
                            if matches!(expr, Expr::Var(Var::Categories)) {
                                return err(
                                    at,
                                    "printing the `.Categories` list is outside the supported subset; use `join` or `range`",
                                );
                            }
                            nodes.push(Node::Print(expr));
                        }
                    }
                }
            }
        }
        Ok((nodes, None))
    }

    fn if_node(&mut self, words: &[(Word, usize)], at: usize) -> Result<Node, TemplateError> {
        if words.is_empty() {
            return err(at, "`if` needs a condition");
        }
        // Prowlarr 2.7.0 does not evaluate an `if` inside another `if`, even with every `else`
        // written: it pairs the tags wrongly and leaves some as text, so
        // `{{ if .b }}{{ if .a }}TT{{ else }}TF{{ end }}{{ else }}F{{ end }}` gives
        // `{{ if .a }}TT{{ else }}F{{ end }}` whatever `.a` and `.b` are (observed 2026-12-06,
        // the rig's `dredgrprobeif` with four nested variants, conditions true and false; see
        // `verify/EXPLAINED.toml` `nested-if`). The corpus never nests them, so it is refused
        // rather than given a meaning Prowlarr does not have. An `if` inside `range` is refused
        // too: unused, and its meaning in Prowlarr is unknown.
        if self.in_if || self.range.is_some() {
            return err(
                at,
                "`if` inside `if` or `range` is not evaluated by Prowlarr and is outside the supported subset",
            );
        }
        let cond = self.pipeline(words, at)?;
        self.in_if = true;
        let result = self.if_branches(at);
        self.in_if = false;
        let (mut then, otherwise) = result?;
        let split =
            u32::try_from(then.len()).map_err(|_| TemplateError { offset: at, message: "`if` too long".into() })?;
        then.extend(otherwise);
        Ok(Node::If { cond, branches: then.into_boxed_slice(), split })
    }

    fn if_branches(&mut self, at: usize) -> Result<(Vec<Node>, Vec<Node>), TemplateError> {
        let (then, end) = self.block()?;
        let otherwise = match end {
            // Prowlarr 2.7.0 leaves an `if` without `else` as text, true or false, with any branch
            // (observed 2026-12-04, the rig's `dredgrprobeif`: `{{ if .Result.a }}x{{ end }}`
            // printed as written, the actions around and inside replaced); the corpus always
            // writes `{{ else }}{{ end }}`. Refused, as an `if` inside an `if`.
            Some((end_at, "end")) => {
                return err(
                    end_at,
                    "`if` without `else`: Prowlarr leaves it as text; write `{{ else }}{{ end }}` for an empty else",
                );
            }
            Some((else_at, _)) => {
                let (otherwise, end) = self.block()?;
                match end {
                    Some((_, "end")) => otherwise,
                    Some((o, _)) => return err(o, "second `else` in one `if`"),
                    None => return err(else_at, "`if` without `end`"),
                }
            }
            None => return err(at, "`if` without `end`"),
        };
        Ok((then, otherwise))
    }

    fn range_node(&mut self, words: &[(Word, usize)], at: usize) -> Result<Node, TemplateError> {
        if self.range.is_some() {
            return err(at, "nested `range` is outside the supported subset");
        }
        let (index, element, rest) = match words {
            [(Word::Dollar(i), _), (Word::Comma, _), (Word::Dollar(e), _), (Word::Assign, _), rest @ ..] => {
                (Some(i.clone()), Some(e.clone()), rest)
            }
            [(Word::Dollar(e), _), (Word::Assign, _), rest @ ..] => (None, Some(e.clone()), rest),
            rest => (None, None, rest),
        };
        let list = match rest {
            [(Word::Field(f), fat)] => resolve(f, *fat)?,
            _ => return err(at, "`range` takes one variable"),
        };
        if !matches!(list, Var::Categories | Var::Query("Categories")) {
            return err(at, "`range` is only supported over `.Categories` and `.Query.Categories`");
        }
        self.range = Some((index.clone(), element.clone()));
        let block = self.block();
        self.range = None;
        let (body, end) = block?;
        match end {
            Some((_, "end")) => {}
            Some((o, _)) => return err(o, "`else` in `range` is outside the supported subset"),
            None => return err(at, "`range` without `end`"),
        }
        Ok(Node::Range { list, body: body.into_boxed_slice() })
    }

    /// A whole action: either a single operand or a function call with arguments.
    fn pipeline(&self, words: &[(Word, usize)], at: usize) -> Result<Expr, TemplateError> {
        let mut depth = 0usize;
        for (word, wat) in words {
            match word {
                Word::Open if depth == MAX_BRACKETS => {
                    return err(*wat, format!("more than {MAX_BRACKETS} nested brackets"));
                }
                Word::Open => depth += 1,
                Word::Close => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        let mut pos = 0;
        let expr = self.call_or_operand(words, &mut pos, at)?;
        if pos != words.len() {
            return err(words[pos].1, "unexpected words after the expression");
        }
        Ok(expr)
    }

    /// At the top of an action or inside brackets, a function name takes all operands up to the
    /// closing bracket.
    fn call_or_operand(&self, words: &[(Word, usize)], pos: &mut usize, at: usize) -> Result<Expr, TemplateError> {
        let Some((word, wat)) = words.get(*pos) else { return err(at, "expected an expression") };
        if let Word::Ident(name) = word {
            *pos += 1;
            let mut args = Vec::new();
            while *pos < words.len() && words[*pos].0 != Word::Close {
                args.push(self.operand(words, pos, at)?);
            }
            return self.call(name, args, *wat);
        }
        self.operand(words, pos, at)
    }

    /// One argument: a variable, a string, or a bracketed expression.
    fn operand(&self, words: &[(Word, usize)], pos: &mut usize, at: usize) -> Result<Expr, TemplateError> {
        let Some((word, wat)) = words.get(*pos) else { return err(at, "expected an operand") };
        *pos += 1;
        match word {
            Word::Field(f) if f.is_empty() => {
                if self.range.is_none() {
                    return err(*wat, "`.` is only meaningful inside `range`");
                }
                Ok(Expr::Dot)
            }
            Word::Field(f) => Ok(Expr::Var(resolve(f, *wat)?)),
            Word::Dollar(name) => match &self.range {
                Some((Some(i), _)) if i == name => Ok(Expr::Local(Local::Index)),
                Some((_, Some(e))) if e == name => Ok(Expr::Local(Local::Element)),
                _ => err(*wat, format!("`${name}` is not declared")),
            },
            Word::Str(s) => Ok(Expr::Str(s.as_str().into())),
            Word::Open => {
                let inner = self.call_or_operand(words, pos, *wat)?;
                match words.get(*pos) {
                    Some((Word::Close, _)) => {
                        *pos += 1;
                        Ok(inner)
                    }
                    _ => err(*wat, "`(` without `)`"),
                }
            }
            Word::Ident(name) => err(*wat, format!("function `{name}` used as an argument without brackets")),
            Word::Close => err(*wat, "unexpected `)`"),
            Word::Comma | Word::Assign => err(*wat, "unexpected punctuation"),
        }
    }

    fn call(&self, name: &str, mut args: Vec<Expr>, at: usize) -> Result<Expr, TemplateError> {
        let n = args.len();
        Ok(match name {
            "and" | "or" if n >= 2 => {
                if name == "and" {
                    Expr::And(args.into_boxed_slice())
                } else {
                    Expr::Or(args.into_boxed_slice())
                }
            }
            "eq" | "ne" if n == 2 => {
                // Prowlarr refuses an empty string here: `eq .Query.Ep ""` fails its search with
                // "Condition operation ... not implemented" (observed 2026-11-11). The corpus
                // compares with `.False` instead.
                if args.iter().any(|a| matches!(a, Expr::Str(s) if s.is_empty())) {
                    return err(
                        at,
                        format!("`{name}` with an empty string is not supported by Prowlarr; compare with .False"),
                    );
                }
                let b = Box::new(args.pop().expect("two"));
                let a = Box::new(args.pop().expect("two"));
                if name == "eq" { Expr::Eq(a, b) } else { Expr::Ne(a, b) }
            }
            "join" if n == 2 => {
                let Some(Expr::Str(sep)) = args.pop() else { return err(at, "`join` takes a variable and a string") };
                Expr::Join(Box::new((args.pop().expect("two"), sep)))
            }
            "re_replace" if n == 3 => {
                let Some(Expr::Str(replacement)) = args.pop() else {
                    return err(at, "`re_replace` takes a variable and two strings");
                };
                let Some(Expr::Str(pattern)) = args.pop() else {
                    return err(at, "`re_replace` takes a variable and two strings");
                };
                let regex = Regex::new(&pattern).map_err(|e| TemplateError { offset: at, message: e.to_string() })?;
                let replacement = Replacement::new(&replacement, &regex);
                Expr::ReReplace(Box::new(args.pop().expect("three")), Box::new((regex, replacement)))
            }
            "and" | "or" | "eq" | "ne" | "join" | "re_replace" => {
                return err(at, format!("wrong number of arguments for `{name}` ({n})"));
            }
            other => return err(at, format!("function `{other}` is outside the supported subset")),
        })
    }
}

/// Resolve a dotted field path (without the leading dot) to a variable.
fn resolve(path: &str, at: usize) -> Result<Var, TemplateError> {
    let (root, rest) = path.split_once('.').map_or((path, None), |(r, rest)| (r, Some(rest)));
    let name = |what: &str| -> Result<Box<str>, TemplateError> {
        match rest {
            Some(n) if !n.is_empty() && !n.contains('.') => Ok(n.into()),
            _ => err(at, format!("`.{root}` needs one {what} name after it")),
        }
    };
    match root {
        "Config" => Ok(Var::Config(name("setting")?)),
        "Result" => Ok(Var::Result(name("field")?)),
        "Query" => {
            let n = name("query variable")?;
            QUERY_VARIABLES
                .iter()
                .find(|q| **q == &*n)
                .map(|q| Var::Query(q))
                .ok_or_else(|| TemplateError { offset: at, message: format!("`.Query.{n}` is not a query variable") })
        }
        "Keywords" if rest.is_none() => Ok(Var::Keywords),
        "Categories" if rest.is_none() => Ok(Var::Categories),
        "True" if rest.is_none() => Ok(Var::True),
        "False" if rest.is_none() => Ok(Var::False),
        "Today" if rest == Some("Year") => Ok(Var::TodayYear),
        "DownloadUri" => {
            match rest {
                Some(r) if r.starts_with("Query.") && r.len() > 6 && !r[6..].contains('.') => {
                    Ok(Var::DownloadUriQuery(r[6..].into()))
                }
                Some(r) => DOWNLOAD_URI_PARTS.iter().find(|p| **p == r).map(|p| Var::DownloadUri(p)).ok_or_else(|| {
                    TemplateError { offset: at, message: format!("`.DownloadUri.{r}` is not supported") }
                }),
                None => err(at, "`.DownloadUri` needs a part name"),
            }
        }
        _ => err(at, format!("unknown variable `.{path}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Map {
        vars: Vec<(Var, Value<'static>)>,
    }

    impl Map {
        fn with(mut self, var: Var, value: &str) -> Self {
            self.vars.push((var, Value::Str(Cow::Owned(value.to_string()))));
            self
        }
        fn list(mut self, var: Var, items: &[&str]) -> Self {
            self.vars.push((var, Value::List(Cow::Owned(items.iter().map(|s| s.to_string()).collect()))));
            self
        }
    }

    impl Context for Map {
        fn var(&self, var: &Var) -> Result<Value<'_>, RenderError> {
            if *var == Var::True {
                return Ok(Value::Str(Cow::Borrowed("True")));
            }
            Ok(self.vars.iter().find(|(v, _)| v == var).map(|(_, v)| v.clone()).unwrap_or(Value::Null))
        }
    }

    fn render(t: &str, ctx: &Map) -> String {
        Template::compile(t).unwrap_or_else(|e| panic!("{t}: {e}")).render(ctx).unwrap()
    }

    fn cfg(n: &str) -> Var {
        Var::Config(n.into())
    }

    fn res(n: &str) -> Var {
        Var::Result(n.into())
    }

    #[test]
    fn plain_text_and_variables() {
        let ctx = Map::default().with(cfg("sitelink"), "https://x/").with(res("_id"), "42");
        assert_eq!(render("{{ .Config.sitelink }}details/{{ .Result._id }}", &ctx), "https://x/details/42");
        assert_eq!(render("no actions", &ctx), "no actions");
        assert_eq!(render("{{ .Result.missing }}", &ctx), "");
        assert!(Template::compile("abc").unwrap().is_literal());
        assert_eq!(Template::compile("").unwrap().literal(), Some(""));
    }

    #[test]
    fn if_else_and_truth() {
        let ctx = Map::default().with(Var::Keywords, "abc").with(res("empty"), "").with(res("f"), "False");
        assert_eq!(render("{{ if .Keywords }}search.php{{ else }}latest.php{{ end }}", &ctx), "search.php");
        assert_eq!(render("{{ if .Result.empty }}a{{ else }}b{{ end }}", &ctx), "b");
        assert_eq!(render("{{ if .Result.missing }}a{{ else }}{{ end }}", &ctx), "");
        assert_eq!(render("{{ if .Result.f }}a{{ else }}{{ end }}", &ctx), "a");
        assert_eq!(render("{{ if .True }}a{{ else }}{{ end }}{{ if .False }}b{{ else }}{{ end }}", &ctx), "a");
        // Prowlarr leaves an `if` without `else` as text (`dredgrprobeif`): refused.
        for t in [
            "{{ if .True }}a{{ end }}",
            "{{ if .False }}{{ .Result.f }}{{ end }}",
            "p{{ .Result.f }}{{ if .True }}x{{ end }}",
        ] {
            assert!(Template::compile(t).is_err(), "{t}");
        }
        // Prowlarr does not evaluate a nested `if`, so it is refused even with every `else`.
        for nested in [
            "{{ if .Keywords }}{{ if .Result.empty }}x{{ else }}y{{ end }}{{ else }}z{{ end }}",
            "{{ if .Keywords }}z{{ else }}{{ if .Result.empty }}x{{ else }}y{{ end }}{{ end }}",
        ] {
            let e = Template::compile(nested).err().unwrap_or_else(|| panic!("nested if is refused: {nested}"));
            assert!(e.message.contains("inside `if`"), "{nested}: {}", e.message);
        }
    }

    #[test]
    fn each_if_branch_renders_all_its_nodes_and_none_of_the_other() {
        let ctx = Map::default().with(Var::Keywords, "k").with(res("t"), "T");
        for (cond, want) in [(".Keywords", true), (".Result.missing", false)] {
            let pick = |then: &str, otherwise: &str| if want { then.to_string() } else { otherwise.to_string() };
            let cases = [
                ("a{{ .Result.t }}b", "c{{ .Keywords }}d{{ .Result.t }}"),
                ("", "x{{ .Keywords }}"),
                ("x{{ .Keywords }}", ""),
                ("{{ .Result.t }}", "{{ .Keywords }}"),
            ];
            for (then, otherwise) in cases {
                let t = format!("<{{{{ if {cond} }}}}{then}{{{{ else }}}}{otherwise}{{{{ end }}}}>");
                let expect = |s: &str| s.replace("{{ .Result.t }}", "T").replace("{{ .Keywords }}", "k");
                assert_eq!(render(&t, &ctx), format!("<{}>", pick(&expect(then), &expect(otherwise))), "{t}");
            }
            let t = format!("<{{{{ if {cond} }}}}a{{{{ .Result.t }}}}{{{{ else }}}}{{{{ end }}}}>");
            assert_eq!(render(&t, &ctx), if want { "<aT>" } else { "<>" }, "{t}");
        }
    }

    #[test]
    fn and_or_return_operands() {
        let ctx = Map::default().with(res("a"), "A").with(res("b"), "B");
        assert_eq!(render("{{ or .Result.x .Result.b .Result.a }}", &ctx), "B");
        assert_eq!(render("{{ or .Result.x .Result.y }}", &ctx), "");
        assert_eq!(render("{{ or (.Result.x) (.Result.a) }}", &ctx), "A");
        assert_eq!(render("{{ if and .Result.a .Result.b }}y{{ else }}{{ end }}", &ctx), "y");
        assert_eq!(render("{{ if and .Result.a .Result.x }}y{{ else }}n{{ end }}", &ctx), "n");
    }

    #[test]
    fn eq_ne_and_nesting() {
        let ctx = Map::default().with(res("cat"), "movie_eng").with(cfg("lang"), "x");
        let t = r#"{{ if or (eq .Result.cat "movie") (or (eq .Result.cat "movie_etc") (eq .Result.cat "movie_eng")) }}2 GB{{ else }}512 MB{{ end }}"#;
        assert_eq!(render(t, &ctx), "2 GB");
        assert_eq!(render(r#"{{ if ne .Result.cat "movie" }}y{{ else }}{{ end }}"#, &ctx), "y");
        assert_eq!(
            render("{{ if and (eq .Query.IMDBID .False) (eq .Query.DoubanID .False) }}none{{ else }}{{ end }}", &ctx),
            "none"
        );
        assert_eq!(
            render(
                r#"{{ if and (.Config.lang) (eq .Result.cat "movie_eng") (.Result.cat) }}y{{ else }}{{ end }}"#,
                &ctx
            ),
            "y"
        );
        // Three `eq` calls under one `or` (world-of-tomorrow-api's `t` input): Go's rules. Prowlarr
        // 2.7.0 throws on this template (KeyNotFoundException '.False', `cargo xtask corpus`,
        // 2026-11-15), so it never searches that indexer; dredgr does (verify/EXPLAINED.toml).
        let t = r#"{{ if or (eq .Result.cat "movie") (eq .Result.cat "tvsearch") (eq .Result.cat "book") }}{{ .Result.cat }}{{ else }}search{{ end }}"#;
        for (cat, want) in
            [("movie", "movie"), ("tvsearch", "tvsearch"), ("book", "book"), ("music", "search"), ("search", "search")]
        {
            assert_eq!(render(t, &Map::default().with(res("cat"), cat)), want, "{cat}");
        }
    }

    #[test]
    fn range_and_join() {
        let ctx = Map::default().list(Var::Categories, &["101", "201", "301"]);
        assert_eq!(render("{{ range .Categories }}&cat{{.}}=1{{end}}", &ctx), "&cat101=1&cat201=1&cat301=1");
        assert_eq!(
            render("{{ range $i, $e := .Categories }}&categories[{{$i}}]={{.}}{{end}}", &ctx),
            "&categories[0]=101&categories[1]=201&categories[2]=301"
        );
        assert_eq!(render("{{ range $i, $e := .Categories }}{{$e}};{{end}}", &ctx), "101;201;301;");
        assert_eq!(render(r#"{{ join .Categories "," }}"#, &ctx), "101,201,301");
        assert_eq!(render("{{ if .Categories }}y{{ else }}n{{ end }}", &ctx), "y");
        assert_eq!(
            render("{{ if .Categories }}y{{ else }}n{{ end }}", &Map::default().list(Var::Categories, &[])),
            "n"
        );
        assert!(
            Template::compile(r#"{{ if eq .Query.Ep "" }}x{{ else }}{{ end }}"#).is_err(),
            "Prowlarr refuses eq with an empty string"
        );
        let t = Template::compile(r#"{{ join .Categories "," }}"#).unwrap();
        assert!(t.render(&Map::default()).is_err(), "join of null fails, as in Prowlarr");
    }

    #[test]
    fn re_replace_uses_dotnet_rules() {
        let ctx = Map::default().with(Var::Keywords, "The Show  2024");
        assert_eq!(render(r#"{{ re_replace .Keywords "\s+" "-" }}"#, &ctx), "The-Show-2024");
        assert_eq!(render(r#"{{ re_replace .Keywords "(.).*" "$1" }}"#, &ctx), "T");
        assert_eq!(
            render(r#"{{ re_replace .Keywords "[']" "" }}"#, &Map::default().with(Var::Keywords, "it's")),
            "its"
        );
    }

    #[test]
    fn names_with_hyphens() {
        let ctx = Map::default().with(cfg("cat-id"), "7");
        assert_eq!(render("{{ .Config.cat-id }}", &ctx), "7");
    }

    #[test]
    fn variables_resolve_strictly() {
        assert!(Template::compile("{{ .Query.IsTVSearch }}").is_ok());
        assert!(Template::compile("{{ .DownloadUri.Query.id }}{{ .DownloadUri.PathAndQuery }}").is_ok());
        assert!(Template::compile("{{ .Today.Year }}").is_ok());
        for bad in [
            "{{ .Query.Nope }}",
            "{{ .Nope }}",
            "{{ .Config }}",
            "{{ .Result.a.b }}",
            "{{ .DownloadUri.Nope }}",
            "{{ .Today.Month }}",
        ] {
            assert!(Template::compile(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn outside_the_subset_is_an_error() {
        for bad in [
            "{{ if .Keywords }}x",
            "{{ end }}",
            "{{ else }}",
            "{{ if .Keywords }}a{{ else }}b{{ else }}c{{ end }}",
            "{{ with .Keywords }}x{{ end }}",
            "{{ len .Categories }}",
            "{{ .Keywords | printf }}",
            "{{- .Keywords }}",
            "{{ .Categories }}",
            "{{ . }}",
            "{{ $x }}",
            "{{ range .Keywords }}x{{ end }}",
            "{{ range .Categories }}{{ range .Categories }}{{ end }}{{ end }}",
            "{{ range .Categories }}a{{ else }}b{{ end }}",
            "{{ eq .Keywords }}",
            r#"{{ re_replace .Keywords "(" "" }}"#,
            "{{ .Keywords",
            "{{ }}",
            "{{if}}",
        ] {
            assert!(Template::compile(bad).is_err(), "{bad} should not compile");
        }
    }

    #[test]
    fn bracket_nesting_is_capped() {
        let nested = |n: usize| format!("{{{{ {}.Keywords{} }}}}", "(".repeat(n), ")".repeat(n));
        assert_eq!(render(&nested(MAX_BRACKETS), &Map::default().with(Var::Keywords, "x")), "x");
        let e = Template::compile(&nested(MAX_BRACKETS + 1)).unwrap_err();
        assert!(e.to_string().contains("nested brackets"), "{e}");
        assert!(Template::compile(&nested(100_000)).is_err());
    }
}
