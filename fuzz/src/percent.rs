//! dredgr-engine's percent-decoding (the `urldecode` filter in UTF-8 and in a definition's
//! single-byte encoding, and the `querystring` filter's decoding) against a plain reference
//! written from their contracts: `+` is a space, `%` and two hex digits a byte, any other `%`
//! itself. The input's first byte picks the encoding, the rest is the text (as UTF-8, invalid
//! bytes as U+FFFD).

use std::borrow::Cow;

use dredgr_engine::encoding::{self, Encoding};
use dredgr_engine::filter::{query_decode, url_decode, url_encode};

const ENCODINGS: [&str; 9] = [
    "utf-8",
    "windows-1251",
    "iso-8859-1",
    "iso-8859-2",
    "windows-1250",
    "windows-1252",
    "windows-1255",
    "windows-1256",
    "windows-874",
];

/// Panics when a decoding differs from the reference or a UTF-8 text does not survive being
/// encoded and decoded again.
pub fn check(input: &[u8]) {
    let Some((&pick, rest)) = input.split_first() else { return };
    let text = String::from_utf8_lossy(rest);
    let enc = encoding::lookup(ENCODINGS[usize::from(pick) % ENCODINGS.len()]).expect("a known encoding");

    let decoded = url_decode(&text);
    assert_eq!(decoded, String::from_utf8_lossy(&reference_bytes(text.as_bytes())), "urldecode of {text:?}");
    if !text.contains(['%', '+']) {
        assert!(matches!(decoded, Cow::Borrowed(_)), "urldecode copied {text:?}, which has nothing to decode");
    }
    assert_eq!(url_decode(&url_encode(&text)), text, "urldecode after urlencode");

    let in_enc = enc.url_decode(&text);
    if enc.is_utf8() {
        assert_eq!(in_enc, decoded, "UTF-8's urldecode of {text:?}");
    } else if text.is_ascii() {
        assert_eq!(in_enc, enc.decode(&reference_bytes(text.as_bytes())), "{}'s urldecode of {text:?}", enc_name(pick));
    }

    let (as_utf8, all_utf8) = reference_query(&text, None);
    assert_eq!(query_decode(&text, &encoding::UTF8), as_utf8, "querystring decoding of {text:?}");
    let want = if all_utf8 || enc.is_utf8() { as_utf8 } else { reference_query(&text, Some(enc)).0 };
    assert_eq!(query_decode(&text, enc), want, "{}'s querystring decoding of {text:?}", enc_name(pick));
}

fn enc_name(pick: u8) -> &'static str {
    ENCODINGS[usize::from(pick) % ENCODINGS.len()]
}

/// The byte of the escape at the start of `b`, if `b` starts with `%` and two hex digits.
fn escape(b: &[u8]) -> Option<u8> {
    match b {
        [b'%', h, l, ..] if h.is_ascii_hexdigit() && l.is_ascii_hexdigit() => {
            u8::from_str_radix(std::str::from_utf8(&[*h, *l]).ok()?, 16).ok()
        }
        _ => None,
    }
}

/// `b` with `+` as a space and each escape as its byte.
fn reference_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(v) = escape(&b[i..]) {
            out.push(v);
            i += 3;
        } else {
            out.push(if b[i] == b'+' { b' ' } else { b[i] });
            i += 1;
        }
    }
    out
}

/// `text` with `+` as a space and each run of escapes decoded: in `enc` when given, else as
/// UTF-8 with each byte of an invalid sequence left as its escape, as written. Whether every
/// run was valid UTF-8.
fn reference_query(text: &str, enc: Option<&Encoding>) -> (String, bool) {
    let b = text.as_bytes();
    let (mut out, mut all_utf8) = (String::new(), true);
    let mut i = 0;
    while i < b.len() {
        if escape(&b[i..]).is_none() {
            let c = text[i..].chars().next().expect("a character");
            out.push(if c == '+' { ' ' } else { c });
            i += c.len_utf8();
            continue;
        }
        let start = i;
        let mut run = Vec::new();
        while let Some(v) = escape(&b[i..]) {
            run.push(v);
            i += 3;
        }
        all_utf8 &= std::str::from_utf8(&run).is_ok();
        match enc {
            Some(enc) => out.push_str(&enc.decode(&run)),
            None => {
                let mut at = 0;
                for chunk in run.utf8_chunks() {
                    out.push_str(chunk.valid());
                    at += chunk.valid().len();
                    let bad = chunk.invalid().len();
                    out.push_str(&text[start + 3 * at..start + 3 * (at + bad)]);
                    at += bad;
                }
            }
        }
    }
    (out, all_utf8)
}
