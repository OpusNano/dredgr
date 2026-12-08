//! A YAML reader that keeps every scalar as the text that was written.
//!
//! Definition values are text to the engine that defines their meaning: `default: no`,
//! `id: 007` and `text: 1.0` must stay `"no"`, `"007"` and `"1.0"`. A general YAML loader would
//! turn them into a boolean, the integer 7 and a float. So this module builds a plain tree from
//! parser events and leaves all typing to the definition loader.

use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scalar {
    pub text: String,
    /// Written without quotes. Only plain scalars can mean "null".
    pub plain: bool,
    /// 1-based line in the source.
    pub line: usize,
}

impl Scalar {
    /// An empty value (`key:`), `~` or `null`, written without quotes.
    pub fn is_null(&self) -> bool {
        self.plain && matches!(self.text.as_str(), "" | "~" | "null" | "Null" | "NULL")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Scalar(Scalar),
    Seq(Vec<Node>, usize),
    /// Entries in source order. Order matters: fields are evaluated in the order written.
    Map(Vec<(Scalar, Node)>, usize),
}

impl Node {
    pub fn line(&self) -> usize {
        match self {
            Node::Scalar(s) => s.line,
            Node::Seq(_, line) | Node::Map(_, line) => *line,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Node::Scalar(_) => "a value",
            Node::Seq(..) => "a list",
            Node::Map(..) => "a mapping",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YamlError {
    pub line: usize,
    pub message: String,
}

/// The deepest nesting of lists and mappings a file may have. Reading, walking and dropping the
/// tree recurse once per level, and definitions are downloaded input; upstream definitions nest
/// about seven deep.
pub const MAX_DEPTH: usize = 64;

enum Frame {
    Seq(Vec<Node>, usize),
    Map(Vec<(Scalar, Node)>, Option<Scalar>, usize),
}

#[derive(Default)]
struct Builder {
    stack: Vec<Frame>,
    root: Option<Node>,
    documents: usize,
    error: Option<YamlError>,
}

impl Builder {
    fn fail(&mut self, line: usize, message: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(YamlError { line, message: message.into() });
        }
    }

    fn push_value(&mut self, node: Node) {
        let line = node.line();
        match self.stack.last_mut() {
            None => {
                if self.root.is_some() {
                    self.fail(line, "more than one top-level value");
                } else {
                    self.root = Some(node);
                }
            }
            Some(Frame::Seq(items, _)) => items.push(node),
            Some(Frame::Map(entries, pending, _)) => match pending.take() {
                Some(key) => entries.push((key, node)),
                None => match node {
                    Node::Scalar(key) => *pending = Some(key),
                    other => self.fail(line, format!("a mapping key must be a plain value, found {}", other.kind())),
                },
            },
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, event: Event, mark: Marker) {
        if self.error.is_some() {
            return;
        }
        let line = mark.line();
        match event {
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
            Event::DocumentStart => {
                self.documents += 1;
                if self.documents > 1 {
                    self.fail(line, "more than one YAML document in the file");
                }
            }
            Event::Alias(_) => self.fail(line, "YAML aliases are not supported in definitions"),
            Event::Scalar(text, style, anchor, tag) => {
                if anchor != 0 {
                    return self.fail(line, "YAML anchors are not supported in definitions");
                }
                if tag.is_some() {
                    return self.fail(line, "YAML tags are not supported in definitions");
                }
                self.push_value(Node::Scalar(Scalar { text, plain: style == TScalarStyle::Plain, line }));
            }
            Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) if anchor != 0 || tag.is_some() => {
                self.fail(line, "YAML anchors and tags are not supported in definitions");
            }
            Event::SequenceStart(..) | Event::MappingStart(..) if self.stack.len() == MAX_DEPTH => {
                self.fail(line, format!("lists and mappings nested more than {MAX_DEPTH} deep"));
            }
            Event::SequenceStart(..) => self.stack.push(Frame::Seq(Vec::new(), line)),
            Event::MappingStart(..) => self.stack.push(Frame::Map(Vec::new(), None, line)),
            Event::SequenceEnd => match self.stack.pop() {
                Some(Frame::Seq(items, start)) => self.push_value(Node::Seq(items, start)),
                _ => self.fail(line, "unbalanced list end"),
            },
            Event::MappingEnd => match self.stack.pop() {
                Some(Frame::Map(entries, None, start)) => self.push_value(Node::Map(entries, start)),
                Some(Frame::Map(_, Some(key), _)) => self.fail(key.line, format!("key `{}` has no value", key.text)),
                _ => self.fail(line, "unbalanced mapping end"),
            },
        }
    }
}

/// Parse one YAML document into a tree of raw scalars, lists and ordered mappings.
pub fn parse(text: &str) -> Result<Node, YamlError> {
    // A byte-order mark at the start of the stream is legal YAML; the parser does not skip it.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut builder = Builder::default();
    let mut parser = Parser::new_from_str(text);
    // Events are pulled one by one: yaml-rust2's `load` recurses once per nesting level, so it
    // would overflow the stack on a deep file before `MAX_DEPTH` could refuse it.
    while builder.error.is_none() {
        let (event, mark) =
            parser.next_token().map_err(|e| YamlError { line: e.marker().line(), message: e.info().to_string() })?;
        let end = event == Event::StreamEnd;
        builder.on_event(event, mark);
        if end {
            break;
        }
    }
    if let Some(error) = builder.error {
        return Err(error);
    }
    builder.root.ok_or(YamlError { line: 1, message: "the file is empty".to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar(node: &Node) -> &Scalar {
        match node {
            Node::Scalar(s) => s,
            other => panic!("expected a scalar, got {other:?}"),
        }
    }

    fn entries(node: &Node) -> &[(Scalar, Node)] {
        match node {
            Node::Map(e, _) => e,
            other => panic!("expected a mapping, got {other:?}"),
        }
    }

    #[test]
    fn scalars_keep_their_written_text() {
        let root = parse("a: no\nb: 007\nc: 1.0\nd: 0_0\ne: \"yes\"\nf: 'x'\ng:\nh: ~\ni: \"\"\n").unwrap();
        let e = entries(&root);
        let text = |i: usize| scalar(&e[i].1).text.as_str();
        assert_eq!((text(0), text(1), text(2), text(3), text(4), text(5)), ("no", "007", "1.0", "0_0", "yes", "x"));
        assert!(scalar(&e[0].1).plain && !scalar(&e[4].1).plain);
        assert!(scalar(&e[6].1).is_null() && scalar(&e[7].1).is_null());
        assert!(!scalar(&e[8].1).is_null(), "a quoted empty string is a value, not null");
    }

    #[test]
    fn mappings_keep_source_order_and_duplicates() {
        let root = parse("z: 1\na: 2\nz: 3\n").unwrap();
        let keys: Vec<&str> = entries(&root).iter().map(|(k, _)| k.text.as_str()).collect();
        assert_eq!(keys, ["z", "a", "z"]);
    }

    #[test]
    fn nested_and_flow_collections() {
        let root = parse("list:\n  - {id: 1, cat: TV}\n  - [a, b]\nmap:\n  k: v\n").unwrap();
        let e = entries(&root);
        let Node::Seq(items, _) = &e[0].1 else { panic!("list") };
        assert_eq!(entries(&items[0]).len(), 2);
        assert!(matches!(&items[1], Node::Seq(inner, _) if inner.len() == 2));
        assert_eq!(e[1].1.line(), 5);
    }

    #[test]
    fn a_leading_byte_order_mark_is_skipped() {
        let root = parse("\u{feff}---\nid: x\n").unwrap();
        assert_eq!(entries(&root)[0].0.text, "id");
        assert_eq!(entries(&root)[0].0.line, 2, "line numbers are unaffected");
    }

    #[test]
    fn rejects_what_definitions_never_use() {
        assert!(parse("a: &x 1\nb: *x\n").is_err());
        assert!(parse("a: !!str 1\n").is_err());
        assert!(parse("---\na: 1\n---\nb: 2\n").is_err());
        assert!(parse("").is_err());
        assert!(parse("a: [1, 2\n").is_err());
        assert!(parse("? [a, b]\n: 1\n").is_err());
    }

    #[test]
    fn nesting_is_capped() {
        let lists = |n: usize| format!("{}x\n", "- ".repeat(n));
        let maps =
            |n: usize| (0..n).map(|i| format!("{}k:\n", " ".repeat(i))).collect::<String>() + &" ".repeat(n) + "x\n";
        assert!(parse(&lists(MAX_DEPTH)).is_ok());
        assert!(parse(&maps(MAX_DEPTH)).is_ok());
        let e = parse(&lists(MAX_DEPTH + 1)).unwrap_err();
        assert!(e.message.contains("nested"), "{e:?}");
        assert!(parse(&maps(MAX_DEPTH + 1)).unwrap_err().message.contains("nested"));
        assert!(parse(&lists(100_000)).is_err());
    }
}
