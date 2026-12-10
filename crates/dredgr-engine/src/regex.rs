//! .NET regular expressions, as definitions write them, run on a Rust engine.
//!
//! Definitions document their patterns as .NET regular expressions. A pattern is translated once,
//! at compile time, into the syntax of `fancy-regex`, which runs it on a linear-time engine when
//! the pattern allows that and on a backtracking engine with a step limit otherwise. Where the two
//! syntaxes mean different things, the translation keeps the .NET meaning:
//!
//! - `$` (outside multiline mode) and `\Z` match at the end or before one final newline.
//! - `{` that does not start a valid quantifier is a literal, and so is `}`.
//! - Inside a character class `[`, `&` and `~` are literals (Rust treats `[` as a nested class
//!   and `&&`, `~~`, `--` as set operations).
//! - `\p{IsBlock}` names a Unicode block; any other `\p{...}` must be one of .NET's general
//!   category names, written as .NET writes them (`L`, `Lu`, `P`...). Scripts, long names, binary
//!   properties and loose spellings, which the Rust engine would accept, do not compile in .NET
//!   and do not compile here (the engine is built without their tables).
//! - Capture groups are numbered the .NET way: unnamed groups first, then named groups.
//!
//! Replacement strings use .NET substitution syntax and are expanded by [`Replacement`], not by
//! the Rust engine, whose syntax differs (`$1a` is a group named `1a` there, group 1 then `a` in
//! .NET).
//!
//! - Balancing groups in .NET's balanced-brackets idiom become a recursive group
//!   ([`balanced_idiom`]).
//!
//! What .NET does not share with this engine is a compile error rather than a guess: other
//! balancing groups, conditionals, character-class subtraction, `\G`, `\c`, octal escapes, and the
//! `m`, `n` and `x` inline options (none of which the corpus uses).
//!
//! Matching options are those of a .NET `Regex` built with no options: case-sensitive, `.` does
//! not match `\n`, Unicode classes. **Probe**: whether Prowlarr passes options of its own.

mod simple;

use std::borrow::Cow;
use std::fmt;

/// Steps the backtracking engine may take for one match attempt before giving up. Inputs are field
/// values and keywords, rarely more than a few kilobytes; the limit is there so a hostile page
/// cannot pin a CPU.
const BACKTRACK_LIMIT: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexError {
    pub pattern: String,
    pub message: String,
}

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "regex `{}`: {}", self.pattern, self.message)
    }
}

impl std::error::Error for RegexError {}

/// Matching gave up: the pattern needed more backtracking than [`BACKTRACK_LIMIT`] allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchError {
    pub pattern: String,
}

impl fmt::Display for MatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "regex `{}` gave up: too much backtracking on this input", self.pattern)
    }
}

impl std::error::Error for MatchError {}

/// A compiled .NET pattern.
#[derive(Clone, Debug)]
pub struct Regex {
    source: String,
    inner: fancy_regex::Regex,
    /// The same pattern when it is a plain run of characters, for finds and captures.
    simple: Option<simple::Simple>,
    /// Index = .NET group number, value = group index in `inner` (`None`: a group that always
    /// reads as unmatched, [`Translated::hidden`]).
    net_to_inner: Vec<Option<usize>>,
    /// Named groups with their .NET number.
    names: Vec<(String, usize)>,
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, RegexError> {
        let err = |message: String| RegexError { pattern: pattern.to_string(), message };
        let translated = translate(pattern).map_err(err)?;
        let inner = fancy_regex::RegexBuilder::new(&translated.pattern)
            .backtrack_limit(BACKTRACK_LIMIT)
            .build()
            .map_err(|e| err(format!("does not compile: {e}")))?;
        if inner.captures_len() != translated.groups.len() + 1 {
            return Err(err(format!(
                "internal: counted {} groups, engine has {}",
                translated.groups.len(),
                inner.captures_len() - 1
            )));
        }
        // .NET numbering: group 0, then unnamed groups in order, then each distinct name in order
        // of first appearance. A repeated name shares one number; the engine keeps the last one
        // that participated, which is what .NET does too.
        let mut net_to_inner = vec![Some(0)];
        for (i, name) in translated.groups.iter().enumerate() {
            if name.is_none() {
                net_to_inner.push(Some(i + 1));
            }
        }
        let mut names: Vec<(String, usize)> = Vec::new();
        for (i, name) in translated.groups.iter().enumerate() {
            if let Some(name) = name {
                if names.iter().any(|(n, _)| n == name) {
                    return Err(err(format!("group name `{name}` is used twice; not supported")));
                }
                names.push((name.clone(), net_to_inner.len()));
                net_to_inner.push((translated.hidden != Some(i)).then_some(i + 1));
            }
        }
        let simple = simple::Simple::new(&translated.pattern);
        Ok(Regex { source: pattern.to_string(), inner, simple, net_to_inner, names })
    }

    /// The pattern as the definition wrote it.
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Number of groups, counting group 0.
    pub fn group_count(&self) -> usize {
        self.net_to_inner.len()
    }

    fn group_by_name(&self, name: &str) -> Option<usize> {
        self.names.iter().find(|(n, _)| n == name).map(|(_, i)| *i)
    }

    fn limit(&self) -> MatchError {
        MatchError { pattern: self.source.clone() }
    }

    pub fn is_match(&self, input: &str) -> Result<bool, MatchError> {
        if let Some(simple) = &self.simple {
            return Ok(simple.find_at(input, 0).is_some());
        }
        self.inner.is_match(input).map_err(|_| self.limit())
    }

    /// The first match, with its groups by .NET number.
    pub fn captures<'t>(&self, input: &'t str) -> Result<Option<Captures<'t, '_>>, MatchError> {
        if let Some(simple) = &self.simple {
            return Ok(simple.find_at(input, 0).map(|whole| Captures {
                input,
                found: Found::Plain(whole),
                regex: self,
            }));
        }
        match self.inner.captures(input) {
            Ok(Some(caps)) => Ok(Some(Captures { input, found: Found::Engine(caps), regex: self })),
            Ok(None) => Ok(None),
            Err(_) => Err(self.limit()),
        }
    }

    /// Replace every match, like .NET `Regex.Replace(input, replacement)`.
    pub fn replace_all<'t>(&self, input: &'t str, replacement: &Replacement) -> Result<Cow<'t, str>, MatchError> {
        let mut out = String::new();
        Ok(if self.replace_all_into(input, replacement, &mut out)? { Cow::Owned(out) } else { Cow::Borrowed(input) })
    }

    /// [`Regex::replace_all`] appended to `out`; `false` (and `out` as it was) when nothing
    /// matched, so the input stands unchanged.
    pub fn replace_all_into(
        &self,
        input: &str,
        replacement: &Replacement,
        out: &mut String,
    ) -> Result<bool, MatchError> {
        let mut last = 0;
        let mut matched = false;
        // Without a group in the replacement, plain matches do: fancy-regex allocates a set of
        // groups for every capture search (one per match and one for the last, failing try),
        // and a filter such as `\s+` to ` ` matches many times per row. Both iterations step
        // over empty matches the same way (fancy-regex's one `next_with`).
        if let Some(simple) = &self.simple {
            while let Some(m) = simple.find_at(input, last) {
                if !matched {
                    out.reserve(input.len());
                    matched = true;
                }
                out.push_str(&input[last..m.start]);
                last = m.end;
                if replacement.uses_groups() {
                    replacement.expand(&Captures { input, found: Found::Plain(m), regex: self }, input, out);
                } else {
                    replacement.expand_whole(m, input, out);
                }
            }
        } else if !replacement.uses_groups() {
            for m in self.inner.find_iter(input) {
                let m = m.map_err(|_| self.limit())?;
                if !matched {
                    out.reserve(input.len());
                    matched = true;
                }
                out.push_str(&input[last..m.start()]);
                replacement.expand_whole(m.range(), input, out);
                last = m.end();
            }
        } else {
            for caps in self.inner.captures_iter(input) {
                let caps = caps.map_err(|_| self.limit())?;
                if !matched {
                    out.reserve(input.len());
                    matched = true;
                }
                let whole = caps.get(0).expect("group 0 always participates");
                out.push_str(&input[last..whole.start()]);
                replacement.expand(&Captures { input, found: Found::Engine(caps), regex: self }, input, out);
                last = whole.end();
            }
        }
        if matched {
            out.push_str(&input[last..]);
        }
        Ok(matched)
    }
}

/// One match and its groups, addressed by .NET group number.
pub struct Captures<'t, 'r> {
    input: &'t str,
    found: Found<'t>,
    regex: &'r Regex,
}

enum Found<'t> {
    Engine(fancy_regex::Captures<'t, str>),
    /// The whole match of [`Regex::simple`], whose groups always take part.
    Plain(std::ops::Range<usize>),
}

impl<'t> Captures<'t, '_> {
    /// Group `n` by .NET number; `None` if it did not participate or does not exist.
    pub fn get(&self, n: usize) -> Option<&'t str> {
        self.range(n).map(|r| &self.input[r])
    }

    /// Group `n`'s byte range in the input, as [`Captures::get`].
    pub fn range(&self, n: usize) -> Option<std::ops::Range<usize>> {
        let inner = (*self.regex.net_to_inner.get(n)?)?;
        match &self.found {
            Found::Engine(caps) => caps.get(inner).map(|m| m.range()),
            Found::Plain(whole) if inner == 0 => Some(whole.clone()),
            Found::Plain(whole) => {
                Some(self.regex.simple.as_ref().expect("plain captures").group(self.input, whole.clone(), inner))
            }
        }
    }
}

/// A .NET replacement string, compiled against the pattern it belongs to (whether `$12` means
/// group 12 or group 1 followed by `2` depends on how many groups the pattern has).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Literal(String),
    Group(usize),
    /// `` $` ``
    Before,
    /// `$'`
    After,
    /// `$+`: the last group (highest .NET number).
    LastGroup,
    /// `$_`
    Input,
}

impl Replacement {
    /// Parse `text` with .NET substitution rules:
    /// `$n` takes the longest run of digits that names an existing group (if no prefix does, the
    /// `$` is literal); `${name}` and `${n}` name a group (literal if there is no such group);
    /// `$$` is `$`; `$&` is the match; `` $` `` and `$'` the text before and after it; `$+` the
    /// last group; `$_` the whole input. Any other `$` is literal. Backslash has no meaning.
    pub fn new(text: &str, regex: &Regex) -> Replacement {
        let groups = regex.group_count();
        let mut parts = Vec::new();
        let mut lit = String::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let Some(rel) = text[i..].find('$') else {
                lit.push_str(&text[i..]);
                break;
            };
            lit.push_str(&text[i..i + rel]);
            i += rel;
            let rest = &text[i + 1..];
            let mut part = None;
            let mut consumed = 1;
            match rest.as_bytes().first() {
                Some(b'$') => {
                    lit.push('$');
                    i += 2;
                    continue;
                }
                Some(b'&') => (part, consumed) = (Some(Part::Group(0)), 2),
                Some(b'`') => (part, consumed) = (Some(Part::Before), 2),
                Some(b'\'') => (part, consumed) = (Some(Part::After), 2),
                Some(b'+') => (part, consumed) = (Some(Part::LastGroup), 2),
                Some(b'_') => (part, consumed) = (Some(Part::Input), 2),
                Some(b'{') => {
                    if let Some(end) = rest.find('}') {
                        let name = &rest[1..end];
                        let group = if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
                            name.parse::<usize>().ok().filter(|&n| n < groups)
                        } else {
                            regex.group_by_name(name)
                        };
                        if let Some(g) = group {
                            (part, consumed) = (Some(Part::Group(g)), end + 2);
                        }
                    }
                }
                Some(b) if b.is_ascii_digit() => {
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    let mut best = None;
                    let mut n: usize = 0;
                    for (k, d) in rest.as_bytes()[..digits].iter().enumerate() {
                        n = match n.checked_mul(10).and_then(|n| n.checked_add(usize::from(d - b'0'))) {
                            Some(n) => n,
                            None => break,
                        };
                        if n < groups {
                            best = Some((n, k + 1));
                        }
                    }
                    if let Some((g, len)) = best {
                        (part, consumed) = (Some(Part::Group(g)), len + 1);
                    }
                }
                _ => {}
            }
            match part {
                Some(p) => {
                    if !lit.is_empty() {
                        parts.push(Part::Literal(std::mem::take(&mut lit)));
                    }
                    parts.push(p);
                    i += consumed;
                }
                None => {
                    lit.push('$');
                    i += 1;
                }
            }
        }
        if !lit.is_empty() {
            parts.push(Part::Literal(lit));
        }
        Replacement { parts }
    }

    /// Whether a part needs the match's groups (group 0 alone is the match's range).
    fn uses_groups(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, Part::Group(n) if *n != 0) || matches!(p, Part::LastGroup))
    }

    /// [`Replacement::expand`] for a replacement without groups ([`Replacement::uses_groups`]),
    /// from the match's range alone.
    fn expand_whole(&self, whole: std::ops::Range<usize>, input: &str, out: &mut String) {
        for part in &self.parts {
            match part {
                Part::Literal(s) => out.push_str(s),
                Part::Group(_) => out.push_str(&input[whole.clone()]),
                Part::Before => out.push_str(&input[..whole.start]),
                Part::After => out.push_str(&input[whole.end..]),
                Part::Input => out.push_str(input),
                Part::LastGroup => unreachable!("a replacement with `$+` uses groups"),
            }
        }
    }

    fn expand(&self, caps: &Captures<'_, '_>, input: &str, out: &mut String) {
        for part in &self.parts {
            match part {
                Part::Literal(s) => out.push_str(s),
                Part::Group(n) => out.push_str(caps.get(*n).unwrap_or("")),
                Part::Before => {
                    let r = caps.range(0).expect("group 0");
                    out.push_str(&input[..r.start]);
                }
                Part::After => {
                    let r = caps.range(0).expect("group 0");
                    out.push_str(&input[r.end..]);
                }
                Part::LastGroup => out.push_str(caps.get(caps.regex.group_count() - 1).unwrap_or("")),
                Part::Input => out.push_str(input),
            }
        }
    }
}

struct Translated {
    pattern: String,
    /// Every capture group in order of its opening parenthesis, with its name if it has one.
    groups: Vec<Option<String>>,
    /// The index in `groups` of a group that reads as unmatched whatever it took
    /// ([`balanced_idiom`]'s).
    hidden: Option<usize>,
}

/// The general categories .NET's `\p{...}` accepts, case-sensitive.
const CATEGORIES: &[&str] = &[
    "L", "Lu", "Ll", "Lt", "Lm", "Lo", "M", "Mn", "Mc", "Me", "N", "Nd", "Nl", "No", "P", "Pc", "Pd", "Ps", "Pe", "Pi",
    "Pf", "Po", "S", "Sm", "Sc", "Sk", "So", "Z", "Zs", "Zl", "Zp", "C", "Cc", "Cf", "Cs", "Co", "Cn",
];

/// Unicode blocks that `\p{Is...}` may name. Only blocks the corpus uses plus a few close
/// relatives; anything else is a compile error so it gets added deliberately.
const BLOCKS: &[(&str, u32, u32)] = &[
    ("BasicLatin", 0x0000, 0x007F),
    ("Latin-1Supplement", 0x0080, 0x00FF),
    ("Greek", 0x0370, 0x03FF),
    ("GreekandCoptic", 0x0370, 0x03FF),
    ("Cyrillic", 0x0400, 0x04FF),
    ("CyrillicSupplement", 0x0500, 0x052F),
    ("Hebrew", 0x0590, 0x05FF),
    ("Arabic", 0x0600, 0x06FF),
    ("Thai", 0x0E00, 0x0E7F),
    ("HangulJamo", 0x1100, 0x11FF),
    ("Hiragana", 0x3040, 0x309F),
    ("Katakana", 0x30A0, 0x30FF),
    ("CJKUnifiedIdeographs", 0x4E00, 0x9FFF),
    ("HangulSyllables", 0xAC00, 0xD7AF),
    ("CJKCompatibilityIdeographs", 0xF900, 0xFAFF),
    ("HalfwidthandFullwidthForms", 0xFF00, 0xFFEF),
];

fn translate(pattern: &str) -> Result<Translated, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut groups = Vec::new();
    let mut i = 0;
    let mut in_class = false;
    let mut class_start = 0;
    let mut numeric_backref = false;
    let mut hidden = None;
    let mut class_escape_before = false;
    const END: &str = r"(?=\n?\z)";

    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let Some(&e) = chars.get(i + 1) else { return Err("pattern ends with a backslash".into()) };
            class_escape_before = in_class && matches!(e, 'd' | 'D' | 'w' | 'W' | 's' | 'S' | 'p' | 'P');
            match e {
                'p' | 'P' if chars.get(i + 2) == Some(&'{') => {
                    let close = chars[i + 3..].iter().position(|&c| c == '}').ok_or("unclosed \\p{")? + i + 3;
                    let name: String = chars[i + 3..close].iter().collect();
                    if let Some(block) = name.strip_prefix("Is") {
                        let &(_, lo, hi) = BLOCKS
                            .iter()
                            .find(|(n, _, _)| *n == block)
                            .ok_or_else(|| format!("Unicode block `{name}` is not supported yet"))?;
                        let range = format!(r"\x{{{lo:04X}}}-\x{{{hi:04X}}}");
                        let negated = e == 'P';
                        match (in_class, negated) {
                            (true, false) => out.push_str(&range),
                            (true, true) => out.push_str(&format!("[^{range}]")),
                            (false, false) => out.push_str(&format!("[{range}]")),
                            (false, true) => out.push_str(&format!("[^{range}]")),
                        }
                    } else {
                        if !CATEGORIES.contains(&name.as_str()) {
                            return Err(format!("`\\{e}{{{name}}}` is not a .NET Unicode category or block"));
                        }
                        out.push('\\');
                        out.push(e);
                        out.push('{');
                        out.push_str(&name);
                        out.push('}');
                    }
                    i = close + 1;
                    continue;
                }
                'Z' if !in_class => out.push_str(END),
                'G' => return Err("`\\G` is not supported".into()),
                'c' => return Err("`\\c` control escapes are not supported".into()),
                'e' => out.push_str(r"\x1B"),
                'u' => {
                    let hex: String = chars.get(i + 2..i + 6).ok_or("`\\u` needs four hex digits")?.iter().collect();
                    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Err("`\\u` needs four hex digits".into());
                    }
                    out.push_str(&format!(r"\x{{{hex}}}"));
                    i += 6;
                    continue;
                }
                '0'..='9' if in_class => return Err("numeric escapes inside a class are not supported".into()),
                '0' => return Err("octal escapes are not supported".into()),
                'k' if chars.get(i + 2) == Some(&'\'') => return Err("`\\k'name'` is not supported".into()),
                '1'..='9' => {
                    // Numbered backreferences use .NET numbering, which differs from the engine's
                    // once named groups exist; checked after the whole pattern is read.
                    numeric_backref = true;
                    out.push('\\');
                    out.push(e);
                }
                _ => {
                    out.push('\\');
                    out.push(e);
                }
            }
            i += 2;
            continue;
        }

        if in_class {
            // After a class escape such as `\s`, .NET reads `-` as a literal hyphen (`[\s-_]`);
            // Rust would read a range and reject it.
            let after_class_escape = std::mem::take(&mut class_escape_before);
            match c {
                '-' if after_class_escape => out.push_str(r"\-"),
                ']' if i == class_start => out.push_str(r"\]"),
                ']' => {
                    out.push(']');
                    in_class = false;
                }
                '[' => out.push_str(r"\["),
                '&' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                '-' if chars.get(i + 1) == Some(&'[') => {
                    return Err("character-class subtraction is not supported".into());
                }
                '-' if chars.get(i + 1) == Some(&'-') => out.push_str(r"\-"),
                _ => out.push(c),
            }
            i += 1;
            continue;
        }

        match c {
            '[' => {
                out.push('[');
                in_class = true;
                i += 1;
                if chars.get(i) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
                class_start = i;
                continue;
            }
            '$' => out.push_str(END),
            '{' => match quantifier_len(&chars[i..]) {
                Some(len) => {
                    out.extend(&chars[i..i + len]);
                    i += len;
                    continue;
                }
                None => out.push_str(r"\{"),
            },
            '}' => out.push_str(r"\}"),
            '(' if chars.get(i + 1) != Some(&'?') => {
                groups.push(None);
                out.push('(');
            }
            '(' if let Some((len, name, body)) = balanced_idiom(&chars[i..]) => {
                if hidden.is_some() {
                    return Err("only one balanced-brackets group is supported".into());
                }
                for (needle, times) in [(format!("<{name}>"), 1), (format!("-{name}>"), 1), (format!("(?({name})"), 1)]
                {
                    if pattern.matches(needle.as_str()).count() != times {
                        return Err(format!(
                            "balancing group `{name}` is used outside the balanced-brackets idiom; not supported"
                        ));
                    }
                }
                hidden = Some(groups.len());
                groups.push(Some(name));
                out.push_str(&body);
                i += len;
                continue;
            }
            '(' => {
                let rest: String = chars[i + 2..].iter().take(3).collect();
                if rest.starts_with('#') {
                    let close = chars[i..].iter().position(|&c| c == ')').ok_or("unclosed comment")? + i;
                    i = close + 1;
                    continue;
                }
                if rest.starts_with("<=") || rest.starts_with("<!") {
                    out.push_str("(?<");
                    i += 3;
                    continue;
                }
                let named = match chars.get(i + 2) {
                    Some('<') => Some('>'),
                    Some('\'') => Some('\''),
                    Some('P') if chars.get(i + 3) == Some(&'<') => Some('>'),
                    _ => None,
                };
                if let Some(close_char) = named {
                    let start = if chars.get(i + 2) == Some(&'P') { i + 4 } else { i + 3 };
                    let close =
                        chars[start..].iter().position(|&c| c == close_char).ok_or("unclosed group name")? + start;
                    let name: String = chars[start..close].iter().collect();
                    if name.contains('-') {
                        return Err("balancing groups are not supported".into());
                    }
                    if name.is_empty()
                        || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
                        || name.starts_with(|c: char| c.is_ascii_digit())
                    {
                        return Err(format!("group name `{name}` is not supported"));
                    }
                    groups.push(Some(name.clone()));
                    out.push_str("(?P<");
                    out.push_str(&name);
                    out.push('>');
                    i = close + 1;
                    continue;
                }
                if chars.get(i + 2) == Some(&'(') {
                    return Err("conditionals are not supported".into());
                }
                let mut j = i + 2;
                while let Some(&f) = chars.get(j) {
                    match f {
                        'i' | 's' | '-' => j += 1,
                        'm' | 'n' | 'x' => return Err(format!("inline option `{f}` is not supported")),
                        _ => break,
                    }
                }
                out.push_str("(?");
                i += 2;
                continue;
            }
            _ => out.push(c),
        }
        i += 1;
    }
    if in_class {
        return Err("unclosed character class".into());
    }
    if numeric_backref && groups.iter().any(Option::is_some) {
        return Err("numbered backreferences together with named groups are not supported".into());
    }
    Ok(Translated { pattern: out, groups, hidden })
}

/// .NET's balanced-brackets idiom at the start of `chars`, written exactly as
/// `(?>[^OC]+|(?<N>)O|(?<-N>)C)*(?(N)(?!))` with `O` and `C` two different brackets (`\(` and
/// `\)`, say; either escaped or, for characters with no meaning of their own, plain, and the class
/// naming the same two in either order): the length it takes, the name `N` and the pattern to run
/// instead, `(?P<N>(?>[^OC]+|O\g<N>C)*)`.
///
/// Why the two mean the same: in .NET each pass of the loop takes one whole run of other
/// characters (the `+` is inside the atomic group, so a run is never split), one `O` (pushing a
/// capture on `N`) or one `C` (popping one, and failing with none left); the conditional at the
/// end fails while `N` holds a capture. So the loop stops at the first `C` with nothing open, and
/// the text it can end with is any prefix of that stretch that ends between two tokens with every
/// `O` closed, tried longest first as the greedy loop gives passes back. The recursive group takes
/// runs and whole bracketed parts, each balanced inside: it can end at exactly the same places,
/// in the same order. Inside a bracketed part there is only one way to match (its content must
/// end at the first `C` with nothing open in it), so making the whole part atomic loses no
/// alternative. After the idiom `N` holds no capture in .NET, so the group stands in for it
/// unmatched ([`Translated::hidden`]); the caller refuses any other use of `N`.
///
/// One difference: the engine recurses at most 20 levels, so brackets nested deeper than that do
/// not match, where .NET has no limit (titles nest one or two levels).
fn balanced_idiom(chars: &[char]) -> Option<(usize, String, String)> {
    let mut at = 0;
    let lit = |at: &mut usize, text: &str| -> Option<()> {
        let n = text.chars().count();
        (chars.get(*at..*at + n)?.iter().copied().eq(text.chars())).then(|| *at += n)
    };
    let bracket = |at: &mut usize, in_class: bool| -> Option<char> {
        match *chars.get(*at)? {
            '\\' => {
                let c = *chars.get(*at + 1)?;
                (c.is_ascii_punctuation()).then(|| *at += 2).map(|()| c)
            }
            c if "<>".contains(c) || in_class && c.is_ascii_punctuation() && !"[]\\^-&~".contains(c) => {
                *at += 1;
                Some(c)
            }
            _ => None,
        }
    };
    let name = |at: &mut usize| -> Option<String> {
        let len = chars[*at..].iter().position(|&c| c == '>')?;
        let name: String = chars[*at..*at + len].iter().collect();
        let ok = !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit());
        *at += len + 1;
        ok.then_some(name)
    };
    lit(&mut at, "(?>[^")?;
    let (a, b) = (bracket(&mut at, true)?, bracket(&mut at, true)?);
    lit(&mut at, "]+|(?<")?;
    let n = name(&mut at)?;
    lit(&mut at, ")")?;
    let open_from = at;
    let open = bracket(&mut at, false)?;
    let open_text: String = chars[open_from..at].iter().collect();
    lit(&mut at, &format!("|(?<-{n}>)"))?;
    let close_from = at;
    let close = bracket(&mut at, false)?;
    let close_text: String = chars[close_from..at].iter().collect();
    lit(&mut at, &format!(")*(?({n})(?!))"))?;
    if open == close || !((a, b) == (open, close) || (a, b) == (close, open)) {
        return None;
    }
    let class = |c: char| if c.is_ascii_punctuation() { format!("\\{c}") } else { c.to_string() };
    let body = format!("(?P<{n}>(?>[^{}{}]+|{open_text}\\g<{n}>{close_text})*)", class(open), class(close));
    Some((at, n, body))
}

/// Length of a .NET quantifier `{n}`, `{n,}` or `{n,m}` at the start of `chars`, if it is one.
fn quantifier_len(chars: &[char]) -> Option<usize> {
    let mut i = 1;
    let digits = |i: &mut usize| {
        let start = *i;
        while chars.get(*i).is_some_and(char::is_ascii_digit) {
            *i += 1;
        }
        *i > start
    };
    if !digits(&mut i) {
        return None;
    }
    if chars.get(i) == Some(&',') {
        i += 1;
        digits(&mut i);
    }
    (chars.get(i) == Some(&'}')).then_some(i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replace(pattern: &str, input: &str, replacement: &str) -> String {
        let re = Regex::new(pattern).unwrap();
        let rep = Replacement::new(replacement, &re);
        re.replace_all(input, &rep).unwrap().into_owned()
    }

    #[test]
    fn dollar_matches_before_a_final_newline() {
        assert_eq!(replace("b$", "ab\n", "X"), "aX\n");
        assert_eq!(replace("b$", "ab", "X"), "aX");
        assert_eq!(replace("b$", "ab\n\n", "X"), "ab\n\n");
        assert_eq!(replace(r"b\Z", "ab\n", "X"), "aX\n");
        // `$` inside a class is a literal dollar.
        assert_eq!(replace("[$]", "a$b", "X"), "aXb");
    }

    #[test]
    fn braces_that_are_not_quantifiers_are_literals() {
        assert_eq!(replace(".+ {(Tags:.+?)}", "Name {Tags:x}", "$1"), "Tags:x");
        assert_eq!(replace("a{2}", "aaa", "X"), "Xa");
        assert_eq!(replace("a{2,}", "aaa", "X"), "X");
        assert_eq!(replace("a{,2}", "a{,2}", "X"), "X");
    }

    #[test]
    fn class_punctuation_is_literal() {
        let re = Regex::new(r##"[\[!"#$%&'()*+,\-.\/:;<=>?@[\]^_`{|}~]"##).unwrap();
        for c in "[!\"#$%&'()*+,-./:;<=>?@[]^_`{|}~".chars() {
            assert!(re.is_match(&c.to_string()).unwrap(), "{c}");
        }
        assert!(!re.is_match("a").unwrap());
        assert!(Regex::new("[]a]").unwrap().is_match("]").unwrap());
        assert!(Regex::new("[a--]").unwrap().is_match("-").unwrap());
        // A hyphen right after a class escape is literal in .NET.
        let re = Regex::new(r"T[\s-_]?(\d)").unwrap();
        for ok in ["T1", "T 1", "T-1", "T_1"] {
            assert!(re.is_match(ok).unwrap(), "{ok}");
        }
        assert!(!re.is_match("T.1").unwrap());
        assert!(Regex::new(r"[\p{L}-_]").unwrap().is_match("-").unwrap());
        assert!(Regex::new(r"[\\s-_]").is_err(), "an escaped backslash then `s-_` is a reversed range");
    }

    #[test]
    fn unicode_blocks() {
        assert_eq!(replace(r"[\p{IsCyrillic}]+", "abc Привет", "X"), "abc X");
        assert_eq!(replace(r"\p{IsCJKUnifiedIdeographs}", "a中b", "X"), "aXb");
        assert_eq!(replace(r"[一-鿿]", "a中b", "X"), "aXb");
        assert!(Regex::new(r"\p{IsNoSuchBlock}").is_err());
    }

    #[test]
    fn only_dotnet_categories() {
        assert_eq!(replace(r"\p{P}+", "a!?b", "X"), "aXb");
        assert_eq!(replace(r"[\P{L}]", "aä1", "X"), "aäX");
        assert_eq!(replace(r"\p{Lu}", "aÄ", "X"), "aX");
        assert_eq!(replace(r"\p{Sc}", "5€", "X"), "5X");
        for name in CATEGORIES {
            assert!(Regex::new(&format!(r"\p{{{name}}}")).is_ok(), "{name}");
        }
        for p in [r"\p{Greek}", r"\p{Letter}", r"\p{lu}", r"\p{Alphabetic}", r"\P{Latin}", r"[\p{Han}]", r"\p{gc=L}"] {
            assert!(Regex::new(p).is_err(), "{p} is not .NET syntax");
        }
    }

    #[test]
    fn dotnet_group_numbering_puts_named_groups_last() {
        let re = Regex::new("(?<n>a)(b)").unwrap();
        let caps = re.captures("ab").unwrap().unwrap();
        assert_eq!(caps.get(1), Some("b"));
        assert_eq!(caps.get(2), Some("a"));
        assert_eq!(replace("(?<n>a)(b)", "ab", "${n}-$1-$2"), "a-b-a");
        assert_eq!(replace("(?'n'a)", "a", "${n}"), "a");
    }

    #[test]
    fn replacement_syntax() {
        // `$1a` is group 1 then `a`; `$12` with two groups is group 1 then `2`.
        assert_eq!(replace("(x)(y)", "xy", "$1a"), "xa");
        assert_eq!(replace("(x)(y)", "xy", "$12"), "x2");
        assert_eq!(replace("(x)", "x", "$2"), "$2");
        assert_eq!(replace("(x)", "x", "${2}"), "${2}");
        assert_eq!(replace("(x)", "x", "$$1"), "$1");
        assert_eq!(replace("b", "abc", "[$`|$&|$']"), "a[a|b|c]c");
        assert_eq!(replace("b", "abc", "$_"), "aabcc");
        assert_eq!(replace("(a)|(b)", "b", "<$1>"), "<>");
        assert_eq!(replace("(a)(b)", "ab", "$+"), "b");
        assert_eq!(replace("x", "x", r"\1$"), r"\1$");
    }

    #[test]
    fn empty_matches_and_no_match() {
        assert_eq!(replace("x*", "abc", "-"), "-a-b-c-");
        assert_eq!(replace("z", "abc", "-"), "abc");
        assert_eq!(replace("^", "abc", ""), "abc");
    }

    #[test]
    fn plain_matches_and_groups_step_alike() {
        for p in ["x*", "^", "$", r"\s+", r"(?<=a)", r"\b", "a|", "a(?=b)", r"\d*", r"(?<q>a)\k<q>", r"(?<!x)\w"] {
            for input in ["", "abc", "a b  c\n", "aab", "x1 22 x\n\nab"] {
                let plain = replace(&format!("(?:{p})"), input, "<$&>");
                assert_eq!(plain, replace(&format!("({p})"), input, "<$1>"), "{p} on {input:?}");
            }
        }
    }

    #[test]
    fn plain_runs_replace_as_the_engine_does() {
        for p in [r"\s+", r"\.", r" & ", r"(?i)Science Fiction", r"(?i)tv movie", r"[\[\]]", r"\S+\s", r"(?i)k+"] {
            assert!(Regex::new(p).unwrap().simple.is_some(), "{p}");
            for input in [
                "",
                "Action, Science Fiction, TV Movie",
                "SCIENCE ſCIENCE  fiction\u{a0}\u{3000}x",
                "a.b..c",
                "\u{212A}k K",
            ] {
                let plain = replace(&format!("(?:{p})"), input, "<$&>");
                let engine = fancy_regex::Regex::new(&format!("({p})")).unwrap();
                assert_eq!(plain, engine.replace_all(input, "<$1>"), "{p} on {input:?}");
                assert_eq!(replace(&format!("({p})"), input, "<$1>"), plain, "{p} on {input:?}");
                assert_eq!(Regex::new(p).unwrap().is_match(input).unwrap(), plain != input, "{p} on {input:?}");
            }
        }
    }

    #[test]
    fn lookaround_and_lazy() {
        assert_eq!(replace(r"(?<=\d)x", "1x ax", "Y"), "1Y ax");
        assert_eq!(replace(r"a(?!b)", "ab ac", "Y"), "ab Yc");
        assert_eq!(replace(r"<.+?>", "<a><b>", "Y"), "YY");
        assert_eq!(replace(r"(?i)ABC", "xabcx", "Y"), "xYx");
    }

    /// .NET's balanced-brackets idiom, as the hawke-uno definition writes it.
    const BALANCED: &str = r"(?>[^()]+|(?<o>)\(|(?<-o>)\))*(?(o)(?!))";

    /// Where .NET's `BALANCED` then `next` matches first in `text`, worked out by hand from .NET's
    /// rules: the leftmost start; from there one token at a time (a whole run of other
    /// characters, a `(`, or a `)` while one is open), stopping at a `)` with none open; the ends
    /// with every `(` closed, longest first, until `next` matches after one.
    fn balanced_reference(text: &str, next: fn(&str) -> bool) -> Option<(usize, usize)> {
        let b = text.as_bytes();
        for start in 0..=b.len() {
            let (mut at, mut depth, mut ends) = (start, 0, vec![start]);
            while at < b.len() {
                match b[at] {
                    b'(' => depth += 1,
                    b')' if depth == 0 => break,
                    b')' => depth -= 1,
                    _ => {
                        while at + 1 < b.len() && !matches!(b[at + 1], b'(' | b')') {
                            at += 1;
                        }
                    }
                }
                at += 1;
                if depth == 0 {
                    ends.push(at);
                }
            }
            if let Some(&end) = ends.iter().rev().find(|&&e| next(&text[e..])) {
                return Some((start, end));
            }
        }
        None
    }

    #[test]
    fn balanced_brackets_idiom_matches_like_dotnet() {
        type Next = fn(&str) -> bool;
        let nexts: [(&str, Next); 5] = [
            ("", |_| true),
            (r"\)", |r| r.starts_with(')')),
            (r"\(", |r| r.starts_with('(')),
            ("$", |r| r.is_empty() || r == "\n"),
            ("(?=b)", |r| r.starts_with('b')),
        ];
        for (next_pattern, next) in nexts {
            let re = Regex::new(&format!("({BALANCED}){next_pattern}")).unwrap();
            let mut texts = vec![String::new()];
            for _ in 0..7 {
                texts = texts.iter().flat_map(|t| "()ab".chars().map(move |c| format!("{t}{c}"))).collect();
                for text in &texts {
                    let got = re.captures(text).unwrap().map(|c| (c.range(1).unwrap(), c.get(2)));
                    let want = balanced_reference(text, next).map(|(s, e)| (s..e, None));
                    assert_eq!(got, want, "`{text}` then `{next_pattern}`");
                }
            }
        }
    }

    #[test]
    fn balanced_brackets_idiom_in_hawke_uno() {
        // hawke-uno's title filter: outer brackets off a title ending `(... - GROUP)`, not `HONE`.
        let pattern = format!(r"\(({BALANCED})(?<!\bHONE)(?<=\s*- [\w]+)\)$");
        let cases = [
            ("Movie (2020) (1080p BluRay x264 - GROUP)", "Movie (2020) 1080p BluRay x264 - GROUP"),
            ("Movie (2020) (1080p (Remux) DTS-HD (5.1) - GROUP)", "Movie (2020) 1080p (Remux) DTS-HD (5.1) - GROUP"),
            ("Movie (2020) (1080p BluRay - HONE)", "Movie (2020) (1080p BluRay - HONE)"),
            ("Movie (2020) (1080p BluRay GROUP)", "Movie (2020) (1080p BluRay GROUP)"),
            ("Movie (1080p (BluRay - GROUP)", "Movie (1080p BluRay - GROUP"),
            ("Movie 1080p - GROUP)", "Movie 1080p - GROUP)"),
        ];
        for (title, want) in cases {
            assert_eq!(replace(&pattern, title, "$1"), want, "{title}");
        }
        // Nested 15 deep still matches (the engine recurses at most 20 levels).
        let deep = format!("({}x{} - G)", "(".repeat(15), ")".repeat(15));
        assert_eq!(replace(&pattern, &deep, "$1"), &deep[1..deep.len() - 1]);
    }

    #[test]
    fn balanced_brackets_group_reads_as_unmatched() {
        // `o` is .NET group 4 (after the unnamed 1 and 2, then `a`), unmatched after the idiom;
        // `b` keeps 5.
        let re = Regex::new(&format!(r"(x)(?<a>y)\(({BALANCED})\)(?<b>z)")).unwrap();
        assert_eq!(re.group_count(), 6);
        let caps = re.captures("xy(1(2)3)z").unwrap().unwrap();
        assert_eq!(
            (caps.get(1), caps.get(2), caps.get(3), caps.get(4), caps.get(5)),
            (Some("x"), Some("1(2)3"), Some("y"), None, Some("z"))
        );
        assert_eq!(replace(&format!(r"\(({BALANCED})\)"), "(a)", "[$1|$2|${o}|$+]"), "[a|||]");
        assert_eq!(replace(r"\[((?>[^\]\[]+|(?<d>)\[|(?<-d>)\])*(?(d)(?!)))\]", "[a[b]c]", "$1"), "a[b]c");
        assert_eq!(replace(r"<((?>[^<>]+|(?<d>)<|(?<-d>)>)*(?(d)(?!)))>", "<a<b>c>", "$1"), "a<b>c");
    }

    #[test]
    fn unsupported_constructs_are_errors() {
        let balancing_elsewhere = [
            format!(r"{BALANCED}\k<o>"),
            format!(r"{BALANCED}(?<o>a)"),
            format!(r"{BALANCED}(?(o)a|b)"),
            format!(r"{BALANCED}{BALANCED}"),
            r"(?>[^()]+|(?<o>)\(|(?<-o>)\))*".to_string(),
            r"(?>[^(]+|(?<o>)\(|(?<-o>)\))*(?(o)(?!))".to_string(),
            r"(?>[^()]+|(?<o>)\(|(?<-o>)\()*(?(o)(?!))".to_string(),
        ];
        for p in &balancing_elsewhere {
            assert!(Regex::new(p).is_err(), "{p} should not compile");
        }
        for p in [r"(?<o>)\((?<-o>)\)", r"[a-z-[aeiou]]", r"\G", r"(?m)a", r"(?x)a", r"\0", r"\ca", r"(?(1)a|b)"] {
            assert!(Regex::new(p).is_err(), "{p} should not compile");
        }
    }

    #[test]
    fn comments_are_removed() {
        assert_eq!(replace("a(?#note)b", "ab", "X"), "X");
    }
}
