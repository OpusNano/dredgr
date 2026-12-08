//! Filters: the steps a definition applies to a value (`filters`, `keywordsfilters`,
//! `preprocessingfilters`).
//!
//! A filter is compiled once from its name and arguments ([`Filter::compile`]) and then applied
//! to values ([`Filter::apply`]). Compiling checks everything that can be checked without a
//! value: the name, the number and form of the arguments, regular expressions, templates and date
//! formats. Anything outside what the format reference describes is a compile error, never a
//! guess.
//!
//! Arguments that hold `{{` are templates, rendered against the caller's [`Context`] each time the
//! filter runs (the corpus templates `append`, `prepend`, and the replacement of `replace` and
//! `re_replace`). Arguments that steer the filter itself (patterns, separators, indexes, formats)
//! must be fixed text.
//!
//! The behaviour of each filter is this module's reading of the format reference; details the
//! reference leaves open are marked **Probe**, to be settled against Prowlarr with the probe
//! definitions in `rig/defs/`.

use std::fmt;

mod diacritics;

use crate::date::{self, Clock, DateFormat};
use crate::regex::{Regex, Replacement};
use crate::template::{Context, Template};

/// What a filter needs besides its input.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    /// Variables for templated arguments.
    pub ctx: &'a dyn Context,
    /// "Now" and the local zone, for the date filters.
    pub clock: Clock<'a>,
    /// The definition's encoding, for `urlencode`.
    pub encoding: &'static crate::encoding::Encoding,
}

/// Why a filter could not be compiled or applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterError {
    pub filter: String,
    pub message: String,
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "filter `{}`: {}", self.filter, self.message)
    }
}

impl std::error::Error for FilterError {}

#[derive(Clone, Debug)]
pub enum Filter {
    /// `querystring`: the value of one parameter of the URL in the value.
    QueryString(String),
    Prepend(Template),
    Append(Template),
    ToLower,
    ToUpper,
    /// `replace`: every occurrence of fixed text.
    Replace {
        from: String,
        to: Template,
    },
    /// `split`: one piece; a negative index counts from the end.
    Split {
        separator: char,
        index: i64,
    },
    /// `trim`: whitespace, or the given characters.
    Trim(Option<Vec<char>>),
    /// `regexp`: the first match's group 1, or the whole match if the pattern has no group.
    Regexp(Regex),
    ReReplace {
        regex: Regex,
        replacement: Substitution,
    },
    /// `validate`: the allowed words, lowercased.
    Validate(Vec<String>),
    /// `dateparse` and `timeparse`: white space around the text is allowed, and text the layout
    /// does not match passes through unchanged (observed 2026-11-14, `cargo xtask compare`,
    /// `dredgrprobefilter`: ` 08:05 +08:00` through `HH:mm zzz` was 01:05 local today with
    /// either filter, ` 8:05 +08:00` came out as it went in; a `date` field then fails on it).
    DateParse(DateFormat),
    /// `timeago` and `reltime`.
    TimeAgo,
    FuzzyTime,
    HtmlDecode,
    HtmlEncode,
    UrlDecode,
    UrlEncode,
    ValidFilename,
    Diacritics,
    Base64Decode,
    Base64Encode,
    /// `jsonjoinarray`: read the value as JSON, select a node, join an array's elements' text.
    JsonJoinArray {
        path: crate::json::Selector,
        separator: Template,
    },
    /// `strdump` and `hexdump`: debugging output in Prowlarr's log; the value passes unchanged.
    Dump,
    /// `andmatch`: a row filter; a definition with it gets Prowlarr's term filter at the end of
    /// each search ([`crate::search::CompiledDefinition::term_filtered`]). The argument (a length
    /// of the keywords) is checked and changes nothing (observed, `dredgrprobeandmatchn`).
    AndMatch(Option<usize>),
}

/// The replacement of `re_replace`: compiled once if fixed, else per value after rendering.
#[derive(Clone, Debug)]
pub enum Substitution {
    Fixed(Replacement),
    Templated(Template),
}

thread_local! {
    /// A buffer for the next filter output built beside its input ([`spare`]).
    static SPARE: std::cell::Cell<String> = const { std::cell::Cell::new(String::new()) };
}

/// An empty buffer to build a filter's output in: the buffer of an earlier filter's input,
/// handed back by [`give_back`].
fn spare() -> String {
    SPARE.take()
}

/// Keep `buf` for the next [`spare`] (unless it is large: one long value must not stay held).
fn give_back(mut buf: String) {
    if buf.capacity() <= 16 * 1024 {
        buf.clear();
        SPARE.set(buf);
    }
}

fn err<T>(filter: &str, message: impl Into<String>) -> Result<T, FilterError> {
    Err(FilterError { filter: filter.to_string(), message: message.into() })
}

impl Filter {
    /// Compile a filter from its name and arguments as the definition wrote them. A single
    /// argument may be written as a value or as a list of one; the loader passes both as a list.
    pub fn compile(name: &str, args: &[String]) -> Result<Filter, FilterError> {
        let arity = |min: usize, max: usize| -> Result<(), FilterError> {
            if args.len() < min || args.len() > max {
                let want = if min == max { format!("{min}") } else { format!("{min} to {max}") };
                return err(name, format!("takes {want} argument(s), found {}", args.len()));
            }
            Ok(())
        };
        let fixed = |i: usize| -> Result<&str, FilterError> {
            let a = args[i].as_str();
            if a.contains("{{") {
                return err(name, format!("argument {} must be fixed text, not a template", i + 1));
            }
            Ok(a)
        };
        let template = |i: usize| -> Result<Template, FilterError> {
            Template::compile(&args[i])
                .or_else(|e| err(name, format!("argument {} is not a valid template: {}", i + 1, e.message)))
        };
        let regex =
            |i: usize| -> Result<Regex, FilterError> { Regex::new(fixed(i)?).or_else(|e| err(name, e.message)) };
        Ok(match name {
            "querystring" => {
                arity(1, 1)?;
                Filter::QueryString(fixed(0)?.to_string())
            }
            "prepend" => {
                arity(1, 1)?;
                Filter::Prepend(template(0)?)
            }
            "append" => {
                arity(1, 1)?;
                Filter::Append(template(0)?)
            }
            "tolower" => {
                arity(0, 0)?;
                Filter::ToLower
            }
            "toupper" => {
                arity(0, 0)?;
                Filter::ToUpper
            }
            "replace" => {
                arity(2, 2)?;
                let from = fixed(0)?;
                if from.is_empty() {
                    return err(name, "the text to replace is empty");
                }
                Filter::Replace { from: from.to_string(), to: template(1)? }
            }
            "split" => {
                arity(2, 2)?;
                let mut sep = fixed(0)?.chars();
                let (Some(separator), None) = (sep.next(), sep.next()) else {
                    return err(name, "the separator must be exactly one character");
                };
                let Ok(index) = fixed(1)?.parse::<i64>() else { return err(name, "the index must be a whole number") };
                Filter::Split { separator, index }
            }
            "trim" => {
                arity(0, 1)?;
                match args.first() {
                    None => Filter::Trim(None),
                    Some(_) if fixed(0)?.is_empty() => return err(name, "the characters to trim are empty"),
                    Some(_) => Filter::Trim(Some(fixed(0)?.chars().collect())),
                }
            }
            "regexp" => {
                arity(1, 1)?;
                Filter::Regexp(regex(0)?)
            }
            "re_replace" => {
                arity(2, 2)?;
                let regex = regex(0)?;
                let replacement = if args[1].contains("{{") {
                    Substitution::Templated(template(1)?)
                } else {
                    Substitution::Fixed(Replacement::new(&args[1], &regex))
                };
                Filter::ReReplace { regex, replacement }
            }
            "validate" => {
                arity(1, 1)?;
                let words: Vec<String> = validate_words(fixed(0)?).map(str::to_lowercase).collect();
                if words.is_empty() {
                    return err(name, "the list of allowed words is empty");
                }
                Filter::Validate(words)
            }
            "dateparse" | "timeparse" => {
                arity(1, 1)?;
                Filter::DateParse(DateFormat::new(fixed(0)?).or_else(|e| err(name, e.0))?)
            }
            "timeago" | "reltime" => {
                arity(0, 0)?;
                Filter::TimeAgo
            }
            // The reference says Prowlarr ignores the argument (`UK`), so it is accepted and ignored.
            "fuzzytime" => {
                arity(0, 1)?;
                Filter::FuzzyTime
            }
            "htmldecode" => {
                arity(0, 0)?;
                Filter::HtmlDecode
            }
            "htmlencode" => {
                arity(0, 0)?;
                Filter::HtmlEncode
            }
            "urldecode" => {
                arity(0, 0)?;
                Filter::UrlDecode
            }
            "urlencode" => {
                arity(0, 0)?;
                Filter::UrlEncode
            }
            "validfilename" => {
                arity(0, 0)?;
                Filter::ValidFilename
            }
            // The reference documents only the argument `replace`.
            "diacritics" => {
                arity(1, 1)?;
                if fixed(0)? != "replace" {
                    return err(name, "the only documented argument is `replace`");
                }
                Filter::Diacritics
            }
            "base64decode" => {
                arity(0, 0)?;
                Filter::Base64Decode
            }
            "base64encode" => {
                arity(0, 0)?;
                Filter::Base64Encode
            }
            "strdump" | "hexdump" => {
                arity(0, 1)?;
                Filter::Dump
            }
            "andmatch" => {
                arity(0, 1)?;
                match args.first() {
                    None => Filter::AndMatch(None),
                    Some(_) => match fixed(0)?.parse::<usize>() {
                        Ok(n) => Filter::AndMatch(Some(n)),
                        Err(_) => return err(name, "the length must be a whole number"),
                    },
                }
            }
            "jsonjoinarray" => {
                arity(2, 2)?;
                let path = crate::json::Selector::new(fixed(0)?).or_else(|e| err(name, e))?;
                Filter::JsonJoinArray { path, separator: template(1)? }
            }
            _ => return err(name, "unknown filter"),
        })
    }

    /// True for filters that apply to whole rows rather than to values.
    pub fn is_row_filter(&self) -> bool {
        matches!(self, Filter::AndMatch(_))
    }

    /// The name used in error messages.
    fn name(&self) -> &'static str {
        match self {
            Filter::QueryString(_) => "querystring",
            Filter::Prepend(_) => "prepend",
            Filter::Append(_) => "append",
            Filter::ToLower => "tolower",
            Filter::ToUpper => "toupper",
            Filter::Replace { .. } => "replace",
            Filter::Split { .. } => "split",
            Filter::Trim(_) => "trim",
            Filter::Regexp(_) => "regexp",
            Filter::ReReplace { .. } => "re_replace",
            Filter::Validate(_) => "validate",
            Filter::DateParse(_) => "dateparse",
            Filter::TimeAgo => "timeago",
            Filter::FuzzyTime => "fuzzytime",
            Filter::HtmlDecode => "htmldecode",
            Filter::HtmlEncode => "htmlencode",
            Filter::UrlDecode => "urldecode",
            Filter::UrlEncode => "urlencode",
            Filter::ValidFilename => "validfilename",
            Filter::Diacritics => "diacritics",
            Filter::Base64Decode => "base64decode",
            Filter::Base64Encode => "base64encode",
            Filter::JsonJoinArray { .. } => "jsonjoinarray",
            Filter::Dump => "strdump",
            Filter::AndMatch(_) => "andmatch",
        }
    }

    pub fn apply(&self, input: String, env: &Env<'_>) -> Result<String, FilterError> {
        let name = self.name();
        let render = |t: &Template| t.render(env.ctx).or_else(|e| err(name, e.0));
        Ok(match self {
            Filter::QueryString(key) => query_lookup(input, key, env.encoding).unwrap_or_default(),
            Filter::Prepend(t) => {
                let mut out = spare();
                t.render_into(env.ctx, &mut out).or_else(|e| err(name, e.0))?;
                out.push_str(&input);
                give_back(input);
                out
            }
            Filter::Append(t) => {
                let mut out = input;
                t.render_into(env.ctx, &mut out).or_else(|e| err(name, e.0))?;
                out
            }
            Filter::ToLower => simple_case(&input, false),
            Filter::ToUpper => simple_case(&input, true),
            Filter::Replace { from, to } => {
                if !input.contains(from.as_str()) {
                    return Ok(input);
                }
                let rendered;
                let to = match to.literal() {
                    Some(to) => to,
                    None => {
                        rendered = render(to)?;
                        &rendered
                    }
                };
                let mut out = spare();
                let mut last = 0;
                for (at, _) in input.match_indices(from.as_str()) {
                    out.push_str(&input[last..at]);
                    out.push_str(to);
                    last = at + from.len();
                }
                out.push_str(&input[last..]);
                give_back(input);
                out
            }
            Filter::Split { separator, index } => {
                let count = input.split(*separator).count();
                let i = if *index < 0 { count as i64 + index } else { *index };
                match usize::try_from(i).ok().and_then(|i| input.split(*separator).nth(i)) {
                    Some(p) => {
                        let start = p.as_ptr() as usize - input.as_ptr() as usize;
                        let end = start + p.len();
                        let mut out = input;
                        out.truncate(end);
                        out.drain(..start);
                        out
                    }
                    None => return err(name, format!("no piece {index} in `{input}`")),
                }
            }
            Filter::Trim(None) => trimmed(input, |c: char| c.is_whitespace()),
            Filter::Trim(Some(chars)) => trimmed(input, |c: char| chars.contains(&c)),
            Filter::Regexp(regex) => {
                let caps = regex.captures(&input).or_else(|e| err(name, e.to_string()))?;
                let group = if regex.group_count() > 1 { 1 } else { 0 };
                let range = caps.and_then(|c| c.range(group)).unwrap_or(0..0);
                let mut out = input;
                out.truncate(range.end);
                out.drain(..range.start);
                out
            }
            Filter::ReReplace { regex, replacement } => {
                let mut out = spare();
                let replaced = match replacement {
                    Substitution::Fixed(r) => regex.replace_all_into(&input, r, &mut out),
                    Substitution::Templated(t) => {
                        regex.replace_all_into(&input, &Replacement::new(&render(t)?, regex), &mut out)
                    }
                };
                if replaced.or_else(|e| err(name, e.to_string()))? {
                    give_back(input);
                    out
                } else {
                    give_back(out);
                    input
                }
            }
            // The allowed words the input holds, in the argument's order, lower-cased, `_` kept
            // (observed 2026-11-14, `cargo xtask compare`, value probe `validstr`: `Comedy|Action`
            // gave `action, comedy`, `science_fiction` stayed as it was).
            Filter::Validate(allowed) => {
                let words: Vec<String> = validate_words(&input).map(str::to_lowercase).collect();
                let kept: Vec<&str> = allowed.iter().filter(|a| words.contains(a)).map(String::as_str).collect();
                kept.join(", ")
            }
            Filter::DateParse(format) => match format.parse(input.trim(), &env.clock) {
                Ok(t) => reuse_for_date(input, t, env.clock.zone),
                Err(_) => input,
            },
            Filter::TimeAgo => {
                let t = date::timeago(&input, &env.clock).or_else(|e| err(name, e.0))?;
                reuse_for_date(input, t, env.clock.zone)
            }
            // A text it cannot read gives an empty value, not a failed row (observed,
            // `dredgrprobefilter` rows 70 and 72: `3 days`, `sometime`).
            Filter::FuzzyTime => match date::fuzzytime(&input, &env.clock) {
                Ok(t) => reuse_for_date(input, t, env.clock.zone),
                Err(_) => String::new(),
            },
            Filter::HtmlDecode => html_decode(&input),
            Filter::HtmlEncode => html_encode(&input),
            // In the definition's encoding (observed: `%CF%F0%E8` is `При` on a
            // windows-1251 site, `Ïðè` on an ISO-8859-1 one).
            Filter::UrlDecode => env.encoding.url_decode(&input).into_owned(),
            // In the definition's encoding (observed: `Ü` is `%DC` on a windows-1252 site,
            // `U` on a windows-1251 one).
            Filter::UrlEncode => {
                let mut out = String::new();
                env.encoding.push_url_encoded(&input, &mut out);
                out
            }
            Filter::ValidFilename => {
                input.chars().map(|c| if INVALID_FILENAME.contains(&c) { '_' } else { c }).collect()
            }
            Filter::Diacritics => diacritics::remove(&input),
            Filter::Base64Decode => match base64_decode(&input) {
                Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                None => return err(name, "not valid base64"),
            },
            Filter::Base64Encode => base64_encode(input.as_bytes()),
            Filter::JsonJoinArray { path, separator } => {
                let doc = crate::json::parse(&input, &env.clock).or_else(|e| err(name, e.to_string()))?;
                match path.select(crate::json::Scope { node: doc.root(), parent: None }) {
                    Some(node) => match node.items() {
                        Some(items) => items.map(|i| i.text()).collect::<Vec<_>>().join(&render(separator)?),
                        None => node.text(),
                    },
                    None => String::new(),
                }
            }
            Filter::Dump => input,
            Filter::AndMatch(_) => return err(name, "is a row filter and cannot be applied to a value"),
        })
    }
}

pub fn apply_all(filters: &[Filter], mut value: String, env: &Env<'_>) -> Result<String, FilterError> {
    for f in filters {
        value = f.apply(value, env)?;
    }
    Ok(value)
}

/// Words for `validate`: split on any of `, /.)(;[]"|:`. **Probe**: whether the argument list is
/// split on the same characters (this reading) or on commas only; a word allowed twice.
fn validate_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| ", /.)(;[]\"|:".contains(c)).filter(|w| !w.is_empty())
}

/// The input without the leading and trailing characters `strip` accepts, in its own buffer.
fn trimmed(mut input: String, strip: impl Fn(char) -> bool) -> String {
    let end = input.trim_end_matches(&strip).len();
    input.truncate(end);
    let start = end - input.trim_start_matches(&strip).len();
    input.drain(..start);
    input
}

/// .NET `ToUpper`/`ToLower` map one character to one character; where Unicode's full mapping
/// would produce several (`ß` to `SS`), the character is left as it is.
fn simple_case(input: &str, upper: bool) -> String {
    input
        .chars()
        .map(|c| {
            let mut m: Box<dyn Iterator<Item = char>> =
                if upper { Box::new(c.to_uppercase()) } else { Box::new(c.to_lowercase()) };
            match (m.next(), m.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

impl Filter {
    /// [`Filter::apply`], or `None` for a `querystring` filter whose key `input` lacks. Its value
    /// is then no value at all rather than empty text: an optional field's `default` does not
    /// stand in for it (observed 2026-11-14, `cargo xtask compare`, `dredgrprobeselres`).
    pub fn apply_present(&self, input: String, env: &Env<'_>) -> Result<Option<String>, FilterError> {
        match self {
            Filter::QueryString(key) => Ok(query_lookup(input, key, env.encoding)),
            _ => self.apply(input, env).map(Some),
        }
    }
}

fn query_key(pair: &str) -> &str {
    pair.split_once('=').map_or(pair, |(k, _)| k)
}

/// The value of `key` in the query part of the link `url`, as the `querystring` filter reads it
/// (`.NET`'s `ParseQueryString`: keys without regard to case, repeated values joined by commas,
/// decoded as on a UTF-8 site); `None` when the link has no such key. For code that reads links
/// itself (Anidex's category).
pub fn query_value(url: &str, key: &str) -> Option<String> {
    query_lookup(url.to_string(), key, &crate::encoding::UTF8)
}

/// The value of `key` in the query part of a URL or relative link. Keys compare without regard to
/// case; a key given more than once yields its values joined by commas; a missing key yields the
/// empty string. **Probe**: all three, which follow .NET's `ParseQueryString` collection. Keys
/// and values are decoded by [`query_decode`] in `encoding`. `None` when the key is missing: no
/// query, and no key equal to it either decoded or as written (a key with `+` or `%` in it, as
/// written, is there with an empty value).
fn query_lookup(mut url: String, key: &str, encoding: &crate::encoding::Encoding) -> Option<String> {
    let Some((_, query)) = url.split_once('?') else {
        give_back(url);
        return None;
    };
    let query = query.split('#').next().unwrap_or("");
    let base = query.as_ptr() as usize - url.as_ptr() as usize;
    let mut out = String::new();
    let mut matches = 0;
    let mut plain: Option<std::ops::Range<usize>> = None;
    for pair in query.split('&') {
        let pair_at = base + (pair.as_ptr() as usize - query.as_ptr() as usize);
        let (k, v) = pair.split_once('=').unwrap_or((pair, &pair[pair.len()..]));
        if query_decode(k, encoding).eq_ignore_ascii_case(key) {
            let v_at = pair_at + (v.as_ptr() as usize - pair.as_ptr() as usize);
            matches += 1;
            let decoded = query_decode(v, encoding);
            if matches == 1 && matches!(decoded, std::borrow::Cow::Borrowed(_)) {
                plain = Some(v_at..v_at + v.len());
            } else {
                if let Some(r) = plain.take() {
                    out.push_str(&url[r]);
                }
                if matches > 1 {
                    out.push(',');
                }
                out.push_str(&decoded);
            }
        }
    }
    if matches == 0 {
        let key_as_written = query.split('&').any(|pair| query_key(pair).eq_ignore_ascii_case(key));
        url.clear();
        if key_as_written {
            return Some(url);
        }
        give_back(url);
        return None;
    }
    match plain {
        Some(r) => {
            url.truncate(r.end);
            url.drain(..r.start);
            Some(url)
        }
        None => Some(out),
    }
}

/// `+` is a space and `%XX` a byte; the bytes are UTF-8 (invalid sequences become U+FFFD). A `%`
/// not followed by two hex digits stays as it is. The `urldecode` filter of a UTF-8 definition
/// (a legacy encoding's: [`crate::encoding::Encoding::url_decode`]).
pub fn url_decode(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['%', '+']) {
        return text.into();
    }
    String::from_utf8_lossy(&percent_decode(text.as_bytes())).into_owned().into()
}

/// `bytes` with `+` as a space and each `%XX` as its byte; a `%` not followed by two hex digits
/// stays as it is.
pub(crate) fn percent_decode(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if let Some(v) = escape_at(b, i) => {
                out.push(v);
                i += 3;
                continue;
            }
            other => out.push(other),
        }
        i += 1;
    }
    out
}

/// The byte of a `%XX` escape at `i`.
fn escape_at(b: &[u8], i: usize) -> Option<u8> {
    if b.get(i) != Some(&b'%') || i + 2 >= b.len() {
        return None;
    }
    Some(hex(b[i + 1])? << 4 | hex(b[i + 2])?)
}

/// How `querystring` decodes a key or value (observed 2026-11-15, `cargo xtask compare`,
/// `dredgrprobeenc` mode `dec`): `+` is a space, a run of `%XX` escapes is UTF-8, and the
/// escapes of bytes that are not valid UTF-8 stay as written (`%CF%F0%E8` stays, `%C3x` too);
/// characters stand for themselves, and a `%` not followed by two hex digits stays. Prowlarr does
/// this in every encoding; dredgr reads every escape of a `text` that has bytes not valid UTF-8
/// in `encoding` when that is a single-byte one (`%CF%F0%E8` is `При` on a windows-1251 site), so
/// a text whose escapes are all UTF-8 decodes the same in every encoding
/// (`verify/EXPLAINED.toml` `querystring-site-encoding`).
pub fn query_decode<'a>(text: &'a str, encoding: &crate::encoding::Encoding) -> std::borrow::Cow<'a, str> {
    if !text.contains(['%', '+']) {
        return text.into();
    }
    let (out, all_utf8) = decode_escape_runs(text, push_utf8_or_escapes);
    if all_utf8 || encoding.is_utf8() {
        return out.into();
    }
    let in_encoding = |run: &[u8], _: &str, out: &mut String| {
        out.push_str(&encoding.decode(run));
        true
    };
    decode_escape_runs(text, in_encoding).0.into()
}

/// `text` with `+` as a space and each run of `%XX` escapes as `run` writes it, given the run's
/// bytes and the escapes as written; and whether `run` answered `true` for every run.
fn decode_escape_runs(text: &str, mut run: impl FnMut(&[u8], &str, &mut String) -> bool) -> (String, bool) {
    let b = text.as_bytes();
    let mut out = String::with_capacity(b.len());
    let mut bytes = Vec::new();
    let mut all = true;
    let mut i = 0;
    while i < b.len() {
        if escape_at(b, i).is_some() {
            let start = i;
            bytes.clear();
            while let Some(v) = escape_at(b, i) {
                bytes.push(v);
                i += 3;
            }
            all &= run(&bytes, &text[start..i], &mut out);
            continue;
        }
        let c = text[i..].chars().next().expect("a character boundary");
        out.push(if c == '+' { ' ' } else { c });
        i += c.len_utf8();
    }
    (out, all)
}

/// `bytes`, decoded from the escapes `written` (three characters a byte), as UTF-8: each
/// invalid sequence as the escapes it was written as. Whether `bytes` were all valid UTF-8.
fn push_utf8_or_escapes(bytes: &[u8], written: &str, out: &mut String) -> bool {
    let mut at = 0;
    while at < bytes.len() {
        match std::str::from_utf8(&bytes[at..]) {
            Ok(s) => {
                out.push_str(s);
                return at == 0;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&bytes[at..at + good]).expect("valid up to here"));
                let bad = e.error_len().unwrap_or(bytes.len() - at - good);
                let from = at + good;
                out.push_str(&written[from * 3..(from + bad) * 3]);
                at = from + bad;
            }
        }
    }
    false
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// .NET `WebUtility.UrlEncode`: letters, digits and `-_.!*()` stay, a space becomes `+`, every
/// other byte of the UTF-8 form is `%XX` with upper-case hex. **Probe**: upper or lower case hex
/// (`HttpUtility` writes lower case).
pub fn url_encode(text: &str) -> String {
    let mut out = String::new();
    push_url_encoded(text, &mut out);
    out
}

/// [`url_encode`] appended to `out`.
pub fn push_url_encoded(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.reserve(text.len());
    let b = text.as_bytes();
    let mut run = 0;
    for (i, &c) in b.iter().enumerate() {
        if URL_KEEP[usize::from(c)] {
            continue;
        }
        if run < i {
            out.push_str(&text[run..i]);
        }
        if c == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(HEX[usize::from(c >> 4)] as char);
            out.push(HEX[usize::from(c & 15)] as char);
        }
        run = i + 1;
    }
    if run < b.len() {
        out.push_str(&text[run..]);
    }
}

/// One byte as [`push_url_encoded`] writes it (a byte of a legacy encoding).
pub(crate) fn push_url_encoded_byte(c: u8, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if URL_KEEP[usize::from(c)] {
        out.push(char::from(c));
    } else if c == b' ' {
        out.push('+');
    } else {
        out.push('%');
        out.push(HEX[usize::from(c >> 4)] as char);
        out.push(HEX[usize::from(c & 15)] as char);
    }
}

/// The bytes [`push_url_encoded`] keeps as they are.
static URL_KEEP: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 256 {
        t[c] =
            matches!(c as u8, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')');
        c += 1;
    }
    t
};

/// Characters `validfilename` replaces with `_`: those .NET forbids in a file name on Linux,
/// where Prowlarr runs here (observed 2026-11-17, `cargo xtask login dl-hash`: `Mock:
/// Release / One? & "Two"` gave `Mock: Release _ One? & "Two"`, and `*` was kept). Prowlarr on
/// Windows would replace `"<>|:*?\\` and control characters too; the reference's example (which
/// removes `?<>*`) matches neither.
const INVALID_FILENAME: &[char] = &['/', '\0'];

/// .NET `WebUtility.HtmlDecode`: the HTML 4 named entities, `&#N;` and `&#xH;`. Anything else,
/// including an entity without its `;`, stays as it is.
pub fn html_decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest[1..].find(';').filter(|&semi| semi > 0 && semi <= 32).and_then(|semi| {
            let body = &rest[1..1 + semi];
            let c = if let Some(num) = body.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(h) if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                        u32::from_str_radix(h, 16).ok()
                    }
                    None if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) => num.parse().ok(),
                    _ => None,
                };
                n.and_then(char::from_u32)
            } else {
                HTML4_ENTITIES.iter().find(|(name, _)| *name == body).and_then(|(_, cp)| char::from_u32(*cp))
            };
            c.map(|c| (c, semi + 2))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// .NET `WebUtility.HtmlEncode`: `<`, `>`, `"`, `&`, `'` and the characters U+00A0 to U+00FF and
/// beyond the Basic Multilingual Plane become entities.
pub fn html_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '\u{A0}'..='\u{FF}' | '\u{10000}'.. => out.push_str(&format!("&#{};", c as u32)),
            other => out.push(other),
        }
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding (RFC 4648), as .NET's `Convert.ToBase64String`.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard alphabet, padding required (as .NET `Convert.FromBase64String`), whitespace ignored.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (ci, chunk) in clean.chunks(4).enumerate() {
        let last = ci == clean.len() / 4 - 1;
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (i, &b) in chunk.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { B64.iter().position(|&c| c == b)? as u32 };
            n |= v << (18 - 6 * i);
        }
        for i in 0..3 - pad {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

/// The 253 named entities .NET's `WebUtility.HtmlDecode` knows (HTML 4 plus `apos`).
const HTML4_ENTITIES: &[(&str, u32)] = &[
    ("quot", 34),
    ("amp", 38),
    ("apos", 39),
    ("lt", 60),
    ("gt", 62),
    ("nbsp", 160),
    ("iexcl", 161),
    ("cent", 162),
    ("pound", 163),
    ("curren", 164),
    ("yen", 165),
    ("brvbar", 166),
    ("sect", 167),
    ("uml", 168),
    ("copy", 169),
    ("ordf", 170),
    ("laquo", 171),
    ("not", 172),
    ("shy", 173),
    ("reg", 174),
    ("macr", 175),
    ("deg", 176),
    ("plusmn", 177),
    ("sup2", 178),
    ("sup3", 179),
    ("acute", 180),
    ("micro", 181),
    ("para", 182),
    ("middot", 183),
    ("cedil", 184),
    ("sup1", 185),
    ("ordm", 186),
    ("raquo", 187),
    ("frac14", 188),
    ("frac12", 189),
    ("frac34", 190),
    ("iquest", 191),
    ("Agrave", 192),
    ("Aacute", 193),
    ("Acirc", 194),
    ("Atilde", 195),
    ("Auml", 196),
    ("Aring", 197),
    ("AElig", 198),
    ("Ccedil", 199),
    ("Egrave", 200),
    ("Eacute", 201),
    ("Ecirc", 202),
    ("Euml", 203),
    ("Igrave", 204),
    ("Iacute", 205),
    ("Icirc", 206),
    ("Iuml", 207),
    ("ETH", 208),
    ("Ntilde", 209),
    ("Ograve", 210),
    ("Oacute", 211),
    ("Ocirc", 212),
    ("Otilde", 213),
    ("Ouml", 214),
    ("times", 215),
    ("Oslash", 216),
    ("Ugrave", 217),
    ("Uacute", 218),
    ("Ucirc", 219),
    ("Uuml", 220),
    ("Yacute", 221),
    ("THORN", 222),
    ("szlig", 223),
    ("agrave", 224),
    ("aacute", 225),
    ("acirc", 226),
    ("atilde", 227),
    ("auml", 228),
    ("aring", 229),
    ("aelig", 230),
    ("ccedil", 231),
    ("egrave", 232),
    ("eacute", 233),
    ("ecirc", 234),
    ("euml", 235),
    ("igrave", 236),
    ("iacute", 237),
    ("icirc", 238),
    ("iuml", 239),
    ("eth", 240),
    ("ntilde", 241),
    ("ograve", 242),
    ("oacute", 243),
    ("ocirc", 244),
    ("otilde", 245),
    ("ouml", 246),
    ("divide", 247),
    ("oslash", 248),
    ("ugrave", 249),
    ("uacute", 250),
    ("ucirc", 251),
    ("uuml", 252),
    ("yacute", 253),
    ("thorn", 254),
    ("yuml", 255),
    ("OElig", 338),
    ("oelig", 339),
    ("Scaron", 352),
    ("scaron", 353),
    ("Yuml", 376),
    ("fnof", 402),
    ("circ", 710),
    ("tilde", 732),
    ("Alpha", 913),
    ("Beta", 914),
    ("Gamma", 915),
    ("Delta", 916),
    ("Epsilon", 917),
    ("Zeta", 918),
    ("Eta", 919),
    ("Theta", 920),
    ("Iota", 921),
    ("Kappa", 922),
    ("Lambda", 923),
    ("Mu", 924),
    ("Nu", 925),
    ("Xi", 926),
    ("Omicron", 927),
    ("Pi", 928),
    ("Rho", 929),
    ("Sigma", 931),
    ("Tau", 932),
    ("Upsilon", 933),
    ("Phi", 934),
    ("Chi", 935),
    ("Psi", 936),
    ("Omega", 937),
    ("alpha", 945),
    ("beta", 946),
    ("gamma", 947),
    ("delta", 948),
    ("epsilon", 949),
    ("zeta", 950),
    ("eta", 951),
    ("theta", 952),
    ("iota", 953),
    ("kappa", 954),
    ("lambda", 955),
    ("mu", 956),
    ("nu", 957),
    ("xi", 958),
    ("omicron", 959),
    ("pi", 960),
    ("rho", 961),
    ("sigmaf", 962),
    ("sigma", 963),
    ("tau", 964),
    ("upsilon", 965),
    ("phi", 966),
    ("chi", 967),
    ("psi", 968),
    ("omega", 969),
    ("thetasym", 977),
    ("upsih", 978),
    ("piv", 982),
    ("ensp", 8194),
    ("emsp", 8195),
    ("thinsp", 8201),
    ("zwnj", 8204),
    ("zwj", 8205),
    ("lrm", 8206),
    ("rlm", 8207),
    ("ndash", 8211),
    ("mdash", 8212),
    ("lsquo", 8216),
    ("rsquo", 8217),
    ("sbquo", 8218),
    ("ldquo", 8220),
    ("rdquo", 8221),
    ("bdquo", 8222),
    ("dagger", 8224),
    ("Dagger", 8225),
    ("bull", 8226),
    ("hellip", 8230),
    ("permil", 8240),
    ("prime", 8242),
    ("Prime", 8243),
    ("lsaquo", 8249),
    ("rsaquo", 8250),
    ("oline", 8254),
    ("frasl", 8260),
    ("euro", 8364),
    ("image", 8465),
    ("weierp", 8472),
    ("real", 8476),
    ("trade", 8482),
    ("alefsym", 8501),
    ("larr", 8592),
    ("uarr", 8593),
    ("rarr", 8594),
    ("darr", 8595),
    ("harr", 8596),
    ("crarr", 8629),
    ("lArr", 8656),
    ("uArr", 8657),
    ("rArr", 8658),
    ("dArr", 8659),
    ("hArr", 8660),
    ("forall", 8704),
    ("part", 8706),
    ("exist", 8707),
    ("empty", 8709),
    ("nabla", 8711),
    ("isin", 8712),
    ("notin", 8713),
    ("ni", 8715),
    ("prod", 8719),
    ("sum", 8721),
    ("minus", 8722),
    ("lowast", 8727),
    ("radic", 8730),
    ("prop", 8733),
    ("infin", 8734),
    ("ang", 8736),
    ("and", 8743),
    ("or", 8744),
    ("cap", 8745),
    ("cup", 8746),
    ("int", 8747),
    ("there4", 8756),
    ("sim", 8764),
    ("cong", 8773),
    ("asymp", 8776),
    ("ne", 8800),
    ("equiv", 8801),
    ("le", 8804),
    ("ge", 8805),
    ("sub", 8834),
    ("sup", 8835),
    ("nsub", 8836),
    ("sube", 8838),
    ("supe", 8839),
    ("oplus", 8853),
    ("otimes", 8855),
    ("perp", 8869),
    ("sdot", 8901),
    ("lceil", 8968),
    ("rceil", 8969),
    ("lfloor", 8970),
    ("rfloor", 8971),
    ("lang", 9001),
    ("rang", 9002),
    ("loz", 9674),
    ("spades", 9824),
    ("clubs", 9827),
    ("hearts", 9829),
    ("diams", 9830),
];

/// A date filter's output in the buffer its input came in, in Prowlarr's text form for a date
/// it has read (local time, observed). **Probe**: `fuzzytime` of `now`, which Prowlarr may
/// keep in UTC as it does a `date` field's `now`.
fn reuse_for_date(mut buf: String, t: date::Timestamp, zone: &dyn date::Zone) -> String {
    buf.clear();
    date::push_local(t, zone, &mut buf);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::{Timestamp, UTC};
    use crate::template::{Value, Var};

    struct Vars(Vec<(Var, String)>);

    impl Context for Vars {
        fn var(&self, var: &Var) -> Result<Value<'_>, crate::template::RenderError> {
            Ok(self.0.iter().find(|(v, _)| v == var).map_or(Value::Null, |(_, s)| Value::Str(s.as_str().into())))
        }
    }

    #[test]
    fn url_encoding_equals_the_reference() {
        fn reference(text: &str) -> String {
            let mut out = String::new();
            for &b in text.as_bytes() {
                match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')' => {
                        out.push(b as char)
                    }
                    b' ' => out.push('+'),
                    _ => out.push_str(&format!("%{b:02X}")),
                }
            }
            out
        }
        let chars: Vec<char> = (0u8..128).map(char::from).chain(['é', '€', '\u{FFFF}']).collect();
        let plain = "Show.Name.S01E02.1080p";
        for &a in &chars {
            for &b in &chars {
                for at in 0..=plain.len() {
                    let text = format!("{}{a}{b}{}", &plain[..at], &plain[at..]);
                    let mut out = String::from("x");
                    push_url_encoded(&text, &mut out);
                    assert_eq!(out[1..], reference(&text), "{text:?}");
                }
            }
        }
        assert_eq!(url_encode(""), "");
        assert_eq!(url_encode("é"), "%C3%A9");
    }

    fn run_with(name: &str, args: &[&str], input: &str, vars: &Vars) -> Result<String, FilterError> {
        run_in(&crate::encoding::UTF8, name, args, input, vars)
    }

    fn run_in(
        encoding: &'static crate::encoding::Encoding,
        name: &str,
        args: &[&str],
        input: &str,
        vars: &Vars,
    ) -> Result<String, FilterError> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let f = Filter::compile(name, &args)?;
        let env = Env { ctx: vars, clock: Clock { now: Timestamp(1_505_762_244), zone: &UTC }, encoding };
        f.apply(input.to_string(), &env)
    }

    fn run(name: &str, args: &[&str], input: &str) -> String {
        run_with(name, args, input, &Vars(Vec::new())).unwrap()
    }

    #[test]
    fn examples_from_the_format_reference() {
        assert_eq!(run("querystring", &["cat"], "browse.php?cat=123"), "123");
        assert_eq!(run("prepend", &["magnet:?xt=urn:btih:"], "B21F"), "magnet:?xt=urn:btih:B21F");
        assert_eq!(run("append", &["&tr=udp://t:6969"], "magnet:?x"), "magnet:?x&tr=udp://t:6969");
        assert_eq!(run("tolower", &[], "MY MOVIE 1080P"), "my movie 1080p");
        assert_eq!(run("toupper", &[], "my movie 1080p"), "MY MOVIE 1080P");
        assert_eq!(run("replace", &["Y-day", "yesterday"], "Y-day 12:27"), "yesterday 12:27");
        assert_eq!(run("split", &["/", "1"], "sub/45/0"), "45");
        assert_eq!(run("trim", &[], "\u{a0}This Is My Title\u{a0}"), "This Is My Title");
        assert_eq!(run("trim", &["x"], "xxxThis Is My Titlexxx"), "This Is My Title");
        assert_eq!(
            run("regexp", &["Uploaded (.+?),"], "Uploaded 09-14 02:31, Size 282.88 MiB, ULed by"),
            "09-14 02:31"
        );
        assert_eq!(run("re_replace", &["(\\d{2})x(\\d{2})", "S$1E$2"], "12x45"), "S12E45");
        assert_eq!(
            run(
                "validate",
                &["Action, Adventure, Crime, Comedy, Science_Fiction, War"],
                "crime, x264, 1080p, (music), pack, comedy, Science_Fiction, dd5.1, Hip/Hop"
            ),
            "crime, comedy, science_fiction"
        );
        assert_eq!(
            run("dateparse", &["yyyy-MM-dd HH:mm:ss zzz"], "2017-09-18 19:17:24 +00:00"),
            "Mon, 18 Sep 2017 19:17:24 +0"
        );
        assert_eq!(run("timeago", &[], "2 hours and 1 day"), "Sun, 17 Sep 2017 17:17:24 +0");
        assert_eq!(run("fuzzytime", &[], "Yesterday"), "Sun, 17 Sep 2017 00:00:00 +0");
        assert_eq!(
            run("htmldecode", &[], "Anne Rice&#039;s &amp; &eacute;&#x41;&bogus; &amp"),
            "Anne Rice's & éA&bogus; &amp"
        );
        assert_eq!(run("htmlencode", &[], "Anne Rice's <é>"), "Anne Rice&#39;s &lt;&#233;&gt;");
        assert_eq!(
            run("urldecode", &[], "https://z.com/search?q=preacher+s01e10%21%zz"),
            "https://z.com/search?q=preacher s01e10!%zz"
        );
        assert_eq!(run("urlencode", &[], "preacher s01e10/é"), "preacher+s01e10%2F%C3%A9");
        // The reference shows `aFileNameWithInvalidSymbols`, which also drops a space and changes
        // case; no file-name rule does that, so the example is taken as a typo (Probe).
        assert_eq!(
            run("validfilename", &[], "a file?Name>With<Invalid*Symbols/x\0y"),
            "a file?Name>With<Invalid*Symbols_x_y"
        );
        assert_eq!(run("diacritics", &["replace"], "ŠĐČŽšđčćž"), "SĐCZsđccz");
        assert_eq!(run("base64decode", &[], "aMOpbGxv"), "héllo");
        assert_eq!(run("base64encode", &[], "héllo"), "aMOpbGxv");
        assert_eq!(run("strdump", &["title"], "x"), "x");
        assert_eq!(
            run("jsonjoinarray", &["$.result", ""], r#"{"result": ["<tr>a</tr>", "<tr>b</tr>"]}"#),
            "<tr>a</tr><tr>b</tr>"
        );
        assert_eq!(run("jsonjoinarray", &["$.genres", ", "], r#"{"genres": ["Action", "Drama"]}"#), "Action, Drama");
    }

    #[test]
    fn querystring_details() {
        assert_eq!(run("querystring", &["f"], "dl.php?id=1&f=Anne+Rice%26%23039%3Bs#top"), "Anne Rice&#039;s");
        assert_eq!(run("querystring", &["CAT"], "/b?cat=1&x=2&cat=3"), "1,3");
        assert_eq!(run("querystring", &["category[0]"], "b.php?category%5B0%5D=7"), "7");
        assert_eq!(run("querystring", &["cat"], "browse.php"), "");
        assert_eq!(run("querystring", &["cat"], "browse.php?dog=1"), "");
        assert_eq!(query_value("b.php?id=1&cat", "cat").as_deref(), Some(""));
        assert_eq!(query_value("b.php?cat&id=1", "CAT").as_deref(), Some(""));
        assert_eq!(query_value("b.php?cat&cat=2", "cat").as_deref(), Some(",2"));
        // Observed in Prowlarr 2.7.0, the same in every encoding: escapes of bytes that
        // are not UTF-8 stay as written.
        let rows = [
            ("%CF%F0%E8+%E2%E5%F2", "%CF%F0%E8 %E2%E5%F2"),
            ("%D0%9F%D1%80%D0%B8", "При"),
            ("%DE%F3%DF", "%DE%F3%DF"),
            ("Ёж Þó Łą", "Ёж Þó Łą"),
            ("€ 日 😀 Ü", "€ 日 😀 Ü"),
            ("a%2Bb+c%25d%zz%", "a+b c%d%zz%"),
            ("%E2%82%AC", "€"),
            ("%C3x%C3%28", "%C3x%C3("),
        ];
        for (value, want) in rows {
            assert_eq!(run("querystring", &["n"], &format!("x.php?n={value}&m=1")), want, "{value}");
        }
        assert_eq!(query_decode("%E2%82%ACa%E2%82", &crate::encoding::UTF8), "€a%E2%82");
        assert_eq!(query_decode("%e2%82%ac%FF%41", &crate::encoding::UTF8), "€%FFA");
    }

    #[test]
    fn querystring_reads_escapes_that_are_not_utf8_in_the_site_encoding() {
        let q = |encoding: &str, key: &str, link: &str| {
            let encoding = crate::encoding::lookup(encoding).expect("known encoding");
            run_in(encoding, "querystring", &[key], link, &Vars(Vec::new())).unwrap()
        };
        assert_eq!(q("windows-1252", "name", "details.php?id=7&name=Caf%E9+au+lait"), "Café au lait");
        assert_eq!(q("windows-1251", "n", "x.php?n=%CF%F0%E8%E2%E5%F2+%EC%E8%F0&m=1"), "Привет мир");
        assert_eq!(q("ISO-8859-2", "n", "x.php?n=%A3%F3d%BC"), "Łódź");
        assert_eq!(q("windows-1252", "n", "x.php?n=Caf%e9+100%"), "Café 100%");
        assert_eq!(q("UTF-8", "n", "x.php?n=Caf%E9"), "Caf%E9");
        // A text whose escapes are all UTF-8 reads as UTF-8 on any site.
        assert_eq!(q("windows-1251", "n", "x.php?n=%D0%9F%D1%80%D0%B8"), "При");
        assert_eq!(q("windows-1252", "n", "x.php?n=Caf%C3%A9"), "Café");
        assert_eq!(q("windows-1252", "n", "x.php?n=a%2Bb+c%25d%zz%"), "a+b c%d%zz%");
        // Once one escape is not UTF-8 the whole value is the site's; each value decides alone.
        assert_eq!(q("windows-1251", "n", "x.php?n=%D0%9F+%CF"), "Рџ П");
        assert_eq!(q("windows-1251", "a", "x.php?a=%D0%9F&b=%CF"), "П");
        assert_eq!(q("windows-1252", "n", "x.php?n=%E9&N=%C3%A9"), "é,é");
        assert_eq!(q("windows-1251", "кат", "x.php?%EA%E0%F2=5"), "5");
        // The encoding probe's links (`dredgrprobeenc` mode `dec`), where Prowlarr leaves them.
        let rows = [
            ("windows-1251", ["При вет", "ЮуЯ", "ГxГ("]),
            ("ISO-8859-1", ["Ïðè âåò", "Þóß", "ÃxÃ("]),
            ("ISO-8859-2", ["Ďđč âĺň", "Ţóß", "ĂxĂ("]),
        ];
        for (encoding, want) in rows {
            for (value, want) in ["%CF%F0%E8+%E2%E5%F2", "%DE%F3%DF", "%C3x%C3%28"].into_iter().zip(want) {
                assert_eq!(q(encoding, "n", &format!("x.php?n={value}&m=1")), want, "{encoding} {value}");
            }
        }
    }

    #[test]
    fn outputs_built_beside_their_input() {
        for _ in 0..3 {
            assert_eq!(run("replace", &["a", "xy"], "banana"), "bxynxynxy");
            assert_eq!(run("replace", &["na", ""], "banana"), "ba");
            assert_eq!(run("replace", &["q", "z"], "banana"), "banana");
            assert_eq!(run("re_replace", &["\\s+", " "], " a \t b\n\n"), " a b ");
            assert_eq!(run("re_replace", &["z", " "], "abc"), "abc");
            assert_eq!(run("regexp", &["(z)?b"], "abc"), "");
            assert_eq!(run("regexp", &["b+"], "abbbc"), "bbb");
            assert_eq!(run("regexp", &["q(\\d)"], "abc"), "");
            assert_eq!(run("prepend", &["é: "], "x"), "é: x");
            assert_eq!(run("split", &["é", "-2"], "aébéc"), "b");
            assert_eq!(run("trim", &["é"], "ééxéé"), "x");
            assert_eq!(run("trim", &[], " \u{2003}"), "");
        }
    }

    #[test]
    fn split_counts_from_the_end_and_fails_out_of_range() {
        assert_eq!(run("split", &["=", "-1"], "a=b=c"), "c");
        assert_eq!(run("split", &["|", "0"], "x|y"), "x");
        assert!(run_with("split", &["|", "5"], "x|y", &Vars(Vec::new())).is_err());
    }

    #[test]
    fn regexp_without_a_group_or_match() {
        assert_eq!(run("regexp", &["\\d+"], "size 123 MB"), "123");
        assert_eq!(run("regexp", &["(\\d+)"], "no digits"), "");
        assert_eq!(run("regexp", &["(a)|(b)"], "b"), "");
    }

    #[test]
    fn templated_arguments_render_per_value() {
        let vars =
            Vars(vec![(Var::Result("year".into()), "2017".into()), (Var::Config("lang".into()), "MULTi".into())]);
        assert_eq!(
            run_with("append", &["{{ if .Result.year }} ({{ .Result.year }}){{ else }}{{ end }}"], "Title", &vars)
                .unwrap(),
            "Title (2017)"
        );
        assert_eq!(run_with("prepend", &["{{ .Result.year }}."], "x", &vars).unwrap(), "2017.x");
        assert_eq!(
            run_with("replace", &["марта", "March {{ .Result.year }}"], "1 марта", &vars).unwrap(),
            "1 March 2017"
        );
        assert_eq!(
            run_with("re_replace", &["(?i)\\bMULTI\\b", "{{ .Config.lang }}"], "Show MULTI 1080p", &vars).unwrap(),
            "Show MULTi 1080p"
        );
        assert_eq!(
            run_with("re_replace", &["(\\w+) (\\w+)", "{{ .Config.lang }}-$2"], "a b", &vars).unwrap(),
            "MULTi-b"
        );
    }

    #[test]
    fn simple_case_mapping() {
        assert_eq!(run("toupper", &[], "straße"), "STRAßE");
        assert_eq!(run("tolower", &[], "ÀÉÎ"), "àéî");
    }

    #[test]
    fn compile_errors() {
        let bad = |name: &str, args: &[&str]| {
            Filter::compile(name, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).is_err()
        };
        assert!(bad("nosuchfilter", &[]));
        assert!(bad("replace", &["x"]));
        assert!(bad("replace", &["", "y"]));
        assert!(bad("split", &["ab", "0"]));
        assert!(bad("split", &["/", "x"]));
        assert!(bad("re_replace", &["(", "x"]));
        assert!(bad("re_replace", &["{{ .Keywords }}", "x"]));
        assert!(bad("append", &["{{ if }}"]));
        assert!(bad("dateparse", &["yyyy g"]));
        assert!(bad("diacritics", &["strip"]));
        assert!(bad("tolower", &["x"]));
        assert!(bad("andmatch", &["many"]));
        assert!(!bad("andmatch", &["66"]));
        assert!(!bad("fuzzytime", &["UK"]));
    }

    #[test]
    fn date_filters_on_unreadable_values() {
        let none = Vars(Vec::new());
        assert_eq!(run_with("dateparse", &["yyyy-MM-dd"], "yesterday", &none).unwrap(), "yesterday");
        assert_eq!(run_with("timeparse", &["HH:mm zzz"], " 8:05 +08:00", &none).unwrap(), " 8:05 +08:00");
        assert_eq!(
            run("timeparse", &["yyyy-MM-dd HH:mm:ss zzz"], " 2017-09-18 19:17:24 +00:00 "),
            "Mon, 18 Sep 2017 19:17:24 +0"
        );
        assert!(run_with("timeago", &[], "2 fortnights ago", &none).is_err());
        assert_eq!(run_with("fuzzytime", &[], "soon", &none).unwrap(), "");
    }

    #[test]
    fn html_entity_table_is_complete() {
        assert_eq!(HTML4_ENTITIES.len(), 253);
        for (i, (a, _)) in HTML4_ENTITIES.iter().enumerate() {
            assert!(!HTML4_ENTITIES[..i].iter().any(|(b, _)| a == b), "duplicate {a}");
        }
    }
}
