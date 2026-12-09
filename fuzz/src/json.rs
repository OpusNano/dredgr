//! dredgr-engine's JSON reader against `serde_json`: no panic, and both accept or both refuse a
//! document, except where the reader follows Newtonsoft.Json on purpose: it skips a leading byte
//! order mark, refuses nesting deeper than 64 (Newtonsoft's limit; `serde_json`'s is 128), reads
//! a number beyond the range of a double as infinity, and an escaped lone surrogate as U+FFFD;
//! `serde_json` refuses the last two. Input that is not UTF-8 is skipped: responses are decoded to
//! text before the reader sees them. So is the comparison for a document with a string that reads
//! [`RESERVED`]: `serde_json` reads an object with that key as raw JSON, not as an object.

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::json;

/// The key `serde_json` (with its `raw_value` feature, which the fuzz crate's dependencies turn
/// on) keeps for its `RawValue`.
const RESERVED: &str = "$serde_json::private::RawValue";

/// Panics when the reader panics or accepts or refuses unlike `serde_json` outside the
/// differences above.
pub fn check(input: &[u8]) {
    let Ok(text) = std::str::from_utf8(input) else { return };
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    let ours = json::parse(text, &clock).map(|_| ()).map_err(|e| e.to_string());
    if has_string(text, RESERVED) {
        return;
    }
    let as_read = lone_surrogates_replaced(text.strip_prefix('\u{feff}').unwrap_or(text));
    let reference = serde_json::from_str::<serde_json::Value>(&as_read).map(|_| ()).map_err(|e| e.to_string());
    match (&ours, &reference) {
        (Ok(()), Ok(())) | (Err(_), Err(_)) => {}
        (Err(_), Ok(())) if depth(text) > 64 => {}
        (Ok(()), Err(e)) if e.starts_with("number out of range") => {}
        _ => panic!("dredgr: {ours:?}, serde_json: {reference:?}"),
    }
}

/// Whether a string in `text`, its escapes decoded, is `want` (ASCII): `serde_json` compares a key
/// decoded, so an escaped form counts too.
fn has_string(text: &str, want: &str) -> bool {
    let b = text.as_bytes();
    let (mut at, mut decoded) = (0, Vec::with_capacity(want.len() + 1));
    while let Some(open) = b[at..].iter().position(|&c| c == b'"') {
        at += open + 1;
        decoded.clear();
        while at < b.len() && b[at] != b'"' {
            let byte = match b[at] {
                b'\\' => {
                    at += 1;
                    match b.get(at) {
                        Some(b'u') => {
                            let unit = b
                                .get(at + 1..at + 5)
                                .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
                                .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).expect("ASCII"), 16).ok());
                            at += 4;
                            unit.filter(u8::is_ascii).unwrap_or(0xff)
                        }
                        Some(b'b') => 8,
                        Some(b'f') => 12,
                        Some(b'n') => b'\n',
                        Some(b'r') => b'\r',
                        Some(b't') => b'\t',
                        Some(&c @ (b'"' | b'\\' | b'/')) => c,
                        Some(_) => 0xff,
                        None => break,
                    }
                }
                c => c,
            };
            if decoded.len() <= want.len() {
                decoded.push(byte);
            }
            at += 1;
        }
        if decoded == want.as_bytes() {
            return true;
        }
        at += 1;
        if at >= b.len() {
            break;
        }
    }
    false
}

/// `text` with every `\\u` escape of a surrogate not in a high-low pair written as `\\ufffd`, as
/// the reader decodes it.
fn lone_surrogates_replaced(text: &str) -> String {
    let b = text.as_bytes();
    let unit = |at: usize| -> Option<u32> {
        let hex = b.get(at..at + 6)?;
        (hex[0] == b'\\' && hex[1] == b'u' && hex[2..].iter().all(u8::is_ascii_hexdigit))
            .then(|| u32::from_str_radix(std::str::from_utf8(&hex[2..]).expect("ASCII"), 16).expect("hex"))
    };
    let (mut out, mut at, mut copied) = (String::with_capacity(text.len()), 0, 0);
    while at < b.len() {
        if b[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xD800..0xDC00) if unit(at + 6).is_some_and(|lo| (0xDC00..0xE000).contains(&lo)) => at += 12,
            Some(0xD800..0xE000) => {
                out.push_str(&text[copied..at]);
                out.push_str("\\ufffd");
                at += 6;
                copied = at;
            }
            // Any other escape is two bytes, then its digits as ordinary text.
            _ => at += 2,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The deepest nesting of arrays and objects, outside strings.
fn depth(text: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0, false, false);
    for b in text.bytes() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'[' | b'{' if !in_string => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' if !in_string => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}
