//! dredgr-engine's bencode checks (`is_bencode_dict` for a selected link, `is_torrent` for a
//! grabbed file) against a reference parser written apart from them, without recursion: the same
//! verdict on every input. The rules both follow: an integer is `i`, an optional `-`, digits and
//! `e`; a string its length in digits, `:` and that many bytes; a dictionary's keys are strings;
//! nesting deeper than 64 below the top value is refused. The whole input is the body.

use dredgr_engine::search::{is_bencode_dict, is_torrent};

/// Containers open around the deepest value accepted.
const MAX_DEPTH: usize = 64;

/// Panics when a check's verdict differs from the reference's.
pub fn check(input: &[u8]) {
    let parsed = parse(input);
    let whole_dict = input.first() == Some(&b'd') && parsed.is_some_and(|p| p.end == input.len());
    assert_eq!(is_bencode_dict(input), whole_dict, "is_bencode_dict of {:?}", input.escape_ascii().to_string());
    let torrent = input.first() == Some(&b'd') && parsed.is_some_and(|p| p.info);
    assert_eq!(is_torrent(input), torrent, "is_torrent of {:?}", input.escape_ascii().to_string());
    if let Some(p) = parsed.filter(|_| torrent) {
        assert!(is_bencode_dict(&input[..p.end]), "a torrent's dictionary alone is not one");
    }
}

#[derive(Clone, Copy)]
struct Parsed {
    /// Where the first value ends.
    end: usize,
    /// Whether it is a dictionary with a key `info` whose value is a dictionary.
    info: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    List,
    /// A dictionary whose next item is a key.
    Key,
    /// A dictionary whose next item is a value.
    Value,
}

/// The first value of `b`, if it is there whole.
fn parse(b: &[u8]) -> Option<Parsed> {
    let mut stack: Vec<Frame> = Vec::new();
    let (mut i, mut info, mut info_key) = (0, false, false);
    loop {
        let c = *b.get(i)?;
        let top = stack.last().copied();
        if c == b'e' && matches!(top, Some(Frame::List | Frame::Key)) {
            stack.pop();
            i += 1;
        } else {
            if stack.len() > MAX_DEPTH || (top == Some(Frame::Key) && !c.is_ascii_digit()) {
                return None;
            }
            let at_top_value = stack.len() == 1 && top == Some(Frame::Value);
            if at_top_value && info_key && c == b'd' {
                info = true;
            }
            match c {
                b'l' | b'd' => {
                    stack.push(if c == b'd' { Frame::Key } else { Frame::List });
                    i += 1;
                    continue;
                }
                b'i' => i = integer_end(b, i + 1)?,
                b'0'..=b'9' => {
                    let colon = i + b[i..].iter().position(|x| !x.is_ascii_digit())?;
                    if b[colon] != b':' {
                        return None;
                    }
                    let len: usize = std::str::from_utf8(&b[i..colon]).ok()?.parse().ok()?;
                    let end = colon.checked_add(1)?.checked_add(len).filter(|&e| e <= b.len())?;
                    if stack.len() == 1 && top == Some(Frame::Key) {
                        info_key = &b[colon + 1..end] == b"info";
                    }
                    i = end;
                }
                _ => return None,
            }
        }
        match stack.last_mut() {
            None => return Some(Parsed { end: i, info }),
            Some(f @ Frame::Key) => *f = Frame::Value,
            Some(f @ Frame::Value) => *f = Frame::Key,
            Some(Frame::List) => {}
        }
    }
}

/// The end of an integer whose `i` ends just before `i`.
fn integer_end(b: &[u8], mut i: usize) -> Option<usize> {
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    let digits = b.get(i..)?.iter().take_while(|x| x.is_ascii_digit()).count();
    (digits > 0 && *b.get(i + digits)? == b'e').then_some(i + digits + 1)
}
