//! Patterns that are a plain run of single-character steps (`\s+`, `\.`, ` & `,
//! `(?i)(Science Fiction)`), matched without the regex engine.
//!
//! The engine finds a match with a forward pass for its end and a reverse pass for its start,
//! which costs far more than the match itself on the short field values filters see. A step here
//! is one character class taken from the engine's own parse of the pattern (so case folding and
//! `\s` are exactly the engine's), once or repeated greedily with `+`.

use regex_syntax::hir::{Class, Hir, HirKind};

/// A pattern of [`Step`]s whose leftmost-first match needs no backtracking. Every match is at
/// least one character long, and finding all matches in `n` bytes takes at most `n` times the
/// number of steps.
#[derive(Clone, Debug)]
pub(super) struct Simple {
    steps: Vec<Step>,
}

#[derive(Clone, Debug)]
struct Step {
    /// Bit `b` set: ASCII byte `b` is in the class.
    ascii: u128,
    /// Sorted, disjoint, inclusive ranges.
    ranges: Vec<(char, char)>,
    /// `+`: one or more, greedy.
    repeat: bool,
}

impl Step {
    fn new(ranges: Vec<(char, char)>) -> Step {
        let ascii = (0..128u8)
            .filter(|&b| ranges.iter().any(|&(lo, hi)| lo <= b as char && b as char <= hi))
            .fold(0, |m, b| m | 1u128 << b);
        Step { ascii, ranges, repeat: false }
    }

    fn contains(&self, c: char) -> bool {
        if c.is_ascii() {
            return self.ascii >> c as u32 & 1 == 1;
        }
        self.ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi)
    }

    /// The length of the character at the start of `s` when the class has it.
    fn take(&self, s: &[u8]) -> Option<usize> {
        let &b = s.first()?;
        if b < 128 {
            return (self.ascii >> b & 1 == 1).then_some(1);
        }
        let c = first_char(s);
        self.contains(c).then(|| c.len_utf8())
    }

    fn overlaps(&self, other: &Step) -> bool {
        self.ranges.iter().any(|&(a, b)| other.ranges.iter().any(|&(c, d)| a <= d && c <= b))
    }
}

impl Simple {
    /// `pattern` in the engine's syntax; `None` when it is not such a run.
    pub(super) fn new(pattern: &str) -> Option<Simple> {
        let hir = regex_syntax::ParserBuilder::new().build().parse(pattern).ok()?;
        let mut steps = Vec::new();
        push_steps(&hir, &mut steps)?;
        if steps.is_empty() {
            return None;
        }
        // A greedy `+` gives nothing back only when the step after it cannot take what it took:
        // then the first way to match from a start is the only one. Only the first and the last
        // step may repeat: a repeat in between could be walked again from every start before it.
        for (k, w) in steps.windows(2).enumerate() {
            if w[0].repeat && (k > 0 || w[0].overlaps(&w[1])) {
                return None;
            }
        }
        Some(Simple { steps })
    }

    /// The leftmost-first match at or after byte `from` of `input` (a char boundary).
    pub(super) fn find_at(&self, input: &str, from: usize) -> Option<std::ops::Range<usize>> {
        let bytes = input.as_bytes();
        let mut start = from;
        while start < bytes.len() {
            match self.match_here(&bytes[start..]) {
                Ok(len) => return Some(start..start + len),
                Err(next) => start += next,
            }
        }
        None
    }

    /// The length of the match starting at the start of `s` (a char boundary), or where the
    /// next start to try is, in bytes from it.
    fn match_here(&self, s: &[u8]) -> Result<usize, usize> {
        let mut at = 0;
        // After a first step that repeats, every start inside its run takes the same run to the
        // same end and fails the same way after it.
        let mut skip = utf8_len(s[0]);
        for (k, step) in self.steps.iter().enumerate() {
            at += step.take(&s[at..]).ok_or(skip)?;
            if step.repeat {
                while let Some(n) = step.take(&s[at..]) {
                    at += n;
                }
                if k == 0 {
                    skip = at;
                }
            }
        }
        Ok(at)
    }
}

/// The length of the UTF-8 sequence that `lead` starts.
fn utf8_len(lead: u8) -> usize {
    match lead {
        0..0x80 => 1,
        0xC0..0xE0 => 2,
        0xE0..0xF0 => 3,
        _ => 4,
    }
}

/// The character at the start of `s`, which is valid UTF-8 from a char boundary.
fn first_char(s: &[u8]) -> char {
    let n = utf8_len(s[0]);
    std::str::from_utf8(&s[..n]).ok().and_then(|t| t.chars().next()).expect("input is a str cut at a char boundary")
}

fn push_steps(hir: &Hir, steps: &mut Vec<Step>) -> Option<()> {
    match hir.kind() {
        HirKind::Literal(lit) => {
            for c in std::str::from_utf8(&lit.0).ok()?.chars() {
                steps.push(Step::new(vec![(c, c)]));
            }
        }
        HirKind::Class(Class::Unicode(class)) => {
            if class.ranges().is_empty() {
                return None;
            }
            steps.push(Step::new(class.ranges().iter().map(|r| (r.start(), r.end())).collect()));
        }
        HirKind::Capture(cap) => push_steps(&cap.sub, steps)?,
        HirKind::Concat(subs) => {
            for sub in subs {
                push_steps(sub, steps)?;
            }
        }
        HirKind::Repetition(rep) if rep.min == 1 && rep.max.is_none() && rep.greedy => {
            let mut one = Vec::new();
            push_steps(&rep.sub, &mut one)?;
            let [step] = <[Step; 1]>::try_from(one).ok()?;
            if step.repeat {
                return None;
            }
            steps.push(Step { repeat: true, ..step });
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::Simple;

    fn engine_matches(re: &regex_automata::meta::Regex, input: &str) -> Vec<std::ops::Range<usize>> {
        re.find_iter(input).map(|m| m.range()).collect()
    }

    fn simple_matches(simple: &Simple, input: &str) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(m) = simple.find_at(input, at) {
            at = m.end;
            out.push(m);
        }
        out
    }

    /// Deterministic strings over characters where case folding, Unicode whitespace and
    /// multi-byte encodings differ from the ASCII view.
    fn inputs() -> Vec<String> {
        let alphabet: Vec<char> =
            "Ssſ Kk\u{212A}\t\n\r\u{85}\u{a0}\u{3000}.&_ é😀aAFfictionTV Movie-1".chars().collect();
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut out: Vec<String> =
            vec![String::new(), "Action, Science Fiction, TV Movie".into(), "sCIENCE fICTION".into()];
        for _ in 0..3000 {
            let len = (next() % 24) as usize;
            out.push((0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect());
        }
        out
    }

    #[test]
    fn finds_what_the_engine_finds() {
        let patterns = [
            r"\s+",
            r"\s",
            r"\.",
            r" & ",
            r"(?i)(Science Fiction)",
            r"(?i)(TV Movie)",
            r"(?i)s+k",
            r"[^\s]+",
            r"\S+\s",
            r"_+",
            r"(?i)\x{212A}",
            r"[ſ]+s",
        ];
        let inputs = inputs();
        for p in patterns {
            let simple = Simple::new(p).unwrap_or_else(|| panic!("{p:?} is a plain run"));
            let re = regex_automata::meta::Regex::new(p).expect("compiles");
            for input in &inputs {
                assert_eq!(simple_matches(&simple, input), engine_matches(&re, input), "{p:?} on {input:?}");
            }
        }
    }

    #[test]
    fn whitespace_is_the_engines_on_every_character() {
        let simple = Simple::new(r"\s").expect("plain");
        let re = regex_automata::meta::Regex::new(r"\s").expect("compiles");
        let mut buf = [0; 4];
        for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
            let s = c.encode_utf8(&mut buf);
            assert_eq!(simple.find_at(s, 0).is_some(), re.is_match(&*s), "{c:?}");
        }
    }

    #[test]
    fn a_long_run_is_walked_once() {
        let simple = Simple::new(r"\S+\s").expect("plain");
        let input = "a".repeat(1 << 20);
        let t = std::time::Instant::now();
        assert_eq!(simple.find_at(&input, 0), None);
        assert!(t.elapsed() < std::time::Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn patterns_that_may_backtrack_or_look_around_use_the_engine() {
        for p in [
            r"a+a", r"\s+ ", r"(?i)s+S", r"\bWEB\b", r"ab|a", r"a*", r"a?", r"a{2}", r"^a", r"a$", r"", r"(a+)+",
            r"a+?",
        ] {
            assert!(Simple::new(p).is_none(), "{p:?}");
        }
    }
}
