//! dredgr's download link tokens (`links.rs`): a sealed link opens to itself for its indexer and
//! base URL, and to nothing for another indexer or with any character of the token changed,
//! added or removed; arbitrary text opens to nothing without a panic, as a token and as a
//! Prowlarr link; the base64url decoder takes only the canonical form. The input's first four
//! bytes are the indexer id, the next one picks the character of the token to change, the rest
//! is the base URL and the link (as UTF-8, split at the first NUL).

use dredgr_server::links::{LinkKey, ProwlarrLinks, SiteLink, base64url, base64url_decode};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Panics when a token or a decoding breaks a property above.
pub fn check(input: &[u8]) {
    let Some((head, rest)) = input.split_first_chunk::<5>() else { return };
    let indexer = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let text = String::from_utf8_lossy(rest);
    let (base, link) = text.split_once('\0').unwrap_or(("", &text));
    let key = LinkKey::from_bytes(std::array::from_fn(|i| i as u8 * 7));

    let token = key.seal(indexer, base, link);
    assert!(token.bytes().all(|c| B64.contains(&c)), "{token:?} is not base64url");
    let want = match link.strip_prefix(base) {
        Some(after) if !base.is_empty() => SiteLink::AfterBase(after.to_string()),
        _ => SiteLink::Whole(link.to_string()),
    };
    assert_eq!(key.open(indexer, &token), Some(want), "{token:?} does not open to its link");
    assert_eq!(key.open(indexer.wrapping_add(1), &token), None, "opened for another indexer");
    let mut sealer = key.sealer();
    let mut twice = String::new();
    sealer.seal_into(indexer.wrapping_add(1), base, link, &mut twice);
    twice.clear();
    sealer.seal_into(indexer, base, link, &mut twice);
    assert_eq!(twice, token, "a reused sealer's token");

    let at = usize::from(head[4]) % token.len();
    let mut changed = token.clone().into_bytes();
    let pos = B64.iter().position(|&c| c == changed[at]).expect("a base64url character");
    changed[at] = B64[(pos + 1 + usize::from(head[4]) % 63) % 64];
    let changed = String::from_utf8(changed).expect("ASCII");
    assert_eq!(key.open(indexer, &changed), None, "opened with character {at} changed");
    assert_eq!(key.open(indexer, &token[..token.len() - 1]), None, "opened without its last character");
    assert_eq!(key.open(indexer, &format!("{token}A")), None, "opened with a character added");

    if let Some(bytes) = base64url_decode(&text) {
        assert_eq!(base64url(&bytes), text, "decoded from a form base64url does not write");
    }
    assert_eq!(key.open(indexer, &text), None, "arbitrary text opened");
    let prowlarr = ProwlarrLinks::new("0123456789abcdef0123456789abcdef").expect("a 32-byte key");
    let _ = prowlarr.open(&text);
}
