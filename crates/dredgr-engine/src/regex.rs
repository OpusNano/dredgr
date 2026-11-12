//! .NET regular expressions, as definitions write them, run on a Rust engine (D-006).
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
//!   and do not compile here (D-090: the engine is built without their tables).
//! - Capture groups are numbered the .NET way: unnamed groups first, then named groups.
//!
//! Replacement strings use .NET substitution syntax and are expanded by [`Replacement`], not by
//! the Rust engine, whose syntax differs (`$1a` is a group named `1a` there, group 1 then `a` in
//! .NET).
//!
//! What .NET does not share with this engine is a compile error rather than a guess: balancing
//! groups, character-class subtraction, `\G`, `\c`, octal escapes, and the `m`, `n` and `x`
//! inline options (none of which the corpus uses except one balancing-group pattern, risk R1).
//!
//! Matching options are those of a .NET `Regex` built with no options: case-sensitive, `.` does
//! not match `\n`, Unicode classes. Whether Prowlarr passes options of its own is to be settled
//! by the probe harness (`docs/VERIFICATION.md` 2.3).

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
    /// Index = .NET group number, value = group index in `inner`.
    net_to_inner: Vec<usize>,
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
            return Err(err(format!("internal: counted {} groups, engine has {}", translated.groups.len(), inner.captures_len() - 1)));
        }
        // .NET numbering: group 0, then unnamed groups in order, then each distinct name in order
        // of first appearance. A repeated name shares one number; the engine keeps the last one
        // that participated, which is what .NET does too.
        let mut net_to_inner = vec![0];
        for (i, name) in translated.groups.iter().enumerate() {
            if name.is_none() {
                net_to_inner.push(i + 1);
            }
        }
        let mut names: Vec<(String, usize)> = Vec::new();
        for (i, name) in translated.groups.iter().enumerate() {
            if let Some(name) = name {
                if names.iter().any(|(n, _)| n == name) {
                    return Err(err(format!("group name `{name}` is used twice; not supported")));
                }
                names.push((name.clone(), net_to_inner.len()));
                net_to_inner.push(i + 1);
            }
        }
        Ok(Regex { source: pattern.to_string(), inner, net_to_inner, names })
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
        self.inner.is_match(input).map_err(|_| self.limit())
    }

    /// The first match, with its groups by .NET number.
    pub fn captures<'t>(&self, input: &'t str) -> Result<Option<Captures<'t, '_>>, MatchError> {
        match self.inner.captures(input) {
            Ok(Some(caps)) => Ok(Some(Captures { caps, regex: self })),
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
    pub fn replace_all_into(&self, input: &str, replacement: &Replacement, out: &mut String) -> Result<bool, MatchError> {
        let mut last = 0;
        let mut matched = false;
        // Without a group in the replacement, plain matches do: fancy-regex allocates a set of
        // groups for every capture search (one per match and one for the last, failing try),
        // and a filter such as `\s+` to ` ` matches many times per row. Both iterations step
        // over empty matches the same way (fancy-regex's one `next_with`).
        if !replacement.uses_groups() {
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
                replacement.expand(&Captures { caps, regex: self }, input, out);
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
    caps: fancy_regex::Captures<'t, str>,
    regex: &'r Regex,
}

impl<'t> Captures<'t, '_> {
    /// Group `n` by .NET number; `None` if it did not participate or does not exist.
    pub fn get(&self, n: usize) -> Option<&'t str> {
        let inner = *self.regex.net_to_inner.get(n)?;
        self.caps.get(inner).map(|m| m.as_str())
    }

    /// Group `n`'s byte range in the input, as [`Captures::get`].
    pub fn range(&self, n: usize) -> Option<std::ops::Range<usize>> {
        let inner = *self.regex.net_to_inner.get(n)?;
        self.caps.get(inner).map(|m| m.range())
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
            // `i` is at a `$`.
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
}

/// Unicode blocks that `\p{Is...}` may name. Only blocks the corpus uses plus a few close
/// relatives; anything else is a compile error so it gets added deliberately.
/// The general categories .NET's `\p{...}` accepts, case-sensitive.
const CATEGORIES: &[&str] = &[
    "L", "Lu", "Ll", "Lt", "Lm", "Lo", "M", "Mn", "Mc", "Me", "N", "Nd", "Nl", "No", "P", "Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po", "S", "Sm", "Sc",
    "Sk", "So", "Z", "Zs", "Zl", "Zp", "C", "Cc", "Cf", "Cs", "Co", "Cn",
];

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
    // Position (in `chars`) where the current class's content starts, for the leading-`]` rule.
    let mut class_start = 0;
    let mut numeric_backref = false;
    // Inside a class: the previous element was a class escape (`\s`, `\p{L}`...).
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
                        let &(_, lo, hi) = BLOCKS.iter().find(|(n, _, _)| *n == block).ok_or_else(|| format!("Unicode block `{name}` is not supported yet"))?;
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
                '-' if chars.get(i + 1) == Some(&'[') => return Err("character-class subtraction is not supported".into()),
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
            '(' => {
                // `(?` constructs.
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
                    let close = chars[start..].iter().position(|&c| c == close_char).ok_or("unclosed group name")? + start;
                    let name: String = chars[start..close].iter().collect();
                    if name.contains('-') {
                        return Err("balancing groups are not supported (risk R1)".into());
                    }
                    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') || name.starts_with(|c: char| c.is_ascii_digit()) {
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
                // Inline options `(?imsnx-imsnx)` or `(?imsnx-imsnx:...)`.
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
    Ok(Translated { pattern: out, groups })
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
        // `<$&>` takes the path without groups, `<$1>` (the same text here) the one with them.
        for p in ["x*", "^", "$", r"\s+", r"(?<=a)", r"\b", "a|", "a(?=b)", r"\d*", r"(?<q>a)\k<q>", r"(?<!x)\w"] {
            for input in ["", "abc", "a b  c\n", "aab", "x1 22 x\n\nab"] {
                let plain = replace(&format!("(?:{p})"), input, "<$&>");
                assert_eq!(plain, replace(&format!("({p})"), input, "<$1>"), "{p} on {input:?}");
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

    #[test]
    fn unsupported_constructs_are_errors() {
        for p in [r"(?<o>)\((?<-o>)\)", r"[a-z-[aeiou]]", r"\G", r"(?m)a", r"(?x)a", r"\0", r"\ca", r"(?(1)a|b)"] {
            assert!(Regex::new(p).is_err(), "{p} should not compile");
        }
    }

    #[test]
    fn comments_are_removed() {
        assert_eq!(replace("a(?#note)b", "ab", "X"), "X");
    }
}
