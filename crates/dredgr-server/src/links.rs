//! Download links handed to the apps (D-011): opaque, so the site's link (and the passkey in it)
//! never appears in an app's logs or database, and deterministic, so the same release gets the
//! same link on every request (the apps compare links to find where an RSS sync left off;
//! Prowlarr 2.7.0's links change on every request, observed 2026-11-11).
//!
//! The token is AES-SIV (RFC 5297, deterministic authenticated encryption) of the site's link,
//! with the indexer id as associated data, under a key that is created on first start and kept
//! in the data directory. Only dredgr can mint a token, a token only works for its indexer, and
//! a changed token is rejected. Unlike Prowlarr's links, they do not carry the API key: the token
//! itself is what the download route checks.

use aes_siv::KeyInit;
use aes_siv::siv::Aes128Siv;

/// Key length of AES-SIV-128 (two AES-128 keys).
pub const KEY_LEN: usize = 32;

#[derive(Clone)]
pub struct LinkKey([u8; KEY_LEN]);

impl std::fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkKey(..)")
    }
}

impl LinkKey {
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> LinkKey {
        LinkKey(bytes)
    }

    /// The key in `path`, created with fresh random bytes (owner-only permissions) if the file
    /// does not exist.
    pub fn load_or_create(path: &std::path::Path) -> std::io::Result<LinkKey> {
        match std::fs::read(path) {
            Ok(b) if b.len() == KEY_LEN => Ok(LinkKey(b.try_into().expect("checked length"))),
            Ok(_) => Err(std::io::Error::other(format!("{}: not a {KEY_LEN}-byte key", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut key = [0u8; KEY_LEN];
                random_bytes(&mut key)?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                write_private(path, &key)?;
                Ok(LinkKey(key))
            }
            Err(e) => Err(e),
        }
    }

    /// The token for a site link of an indexer.
    pub fn seal(&self, indexer: u32, link: &str) -> String {
        let mut out = String::new();
        self.sealer().seal_into(indexer, link, &mut out);
        out
    }

    /// A sealer for many links (a feed's): the cipher's MAC key is set up once, not per link
    /// (measured: setting it up was about a third of sealing a link).
    pub fn sealer(&self) -> Sealer {
        Sealer { siv: Aes128Siv::new((&self.0).into()), buf: Vec::new() }
    }

    /// The site link inside a token, if the token is one this key minted for this indexer.
    pub fn open(&self, indexer: u32, token: &str) -> Option<String> {
        let sealed = base64url_decode(token)?;
        let mut siv = Aes128Siv::new((&self.0).into());
        let plain = siv.decrypt([indexer.to_be_bytes()], &sealed).ok()?;
        String::from_utf8(plain).ok()
    }
}

/// Seals links with one cipher instance; see [`LinkKey::sealer`].
pub struct Sealer {
    siv: Aes128Siv,
    buf: Vec<u8>,
}

impl Sealer {
    /// Append the token for a site link of an indexer ([`LinkKey::seal`]) to `out`.
    pub fn seal_into(&mut self, indexer: u32, link: &str, out: &mut String) {
        self.buf.clear();
        self.buf.extend_from_slice(link.as_bytes());
        self.siv.encrypt_in_place([indexer.to_be_bytes()], &mut self.buf).expect("AES-SIV encryption does not fail");
        push_base64url(&self.buf, out);
    }
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}

/// Random bytes from the operating system.
pub fn random_bytes(buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read as _;
    std::fs::File::open("/dev/urandom")?.read_exact(buf)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 with the URL alphabet and no padding, so a token needs no escaping in a query.
pub fn base64url(data: &[u8]) -> String {
    let mut out = String::new();
    push_base64url(data, &mut out);
    out
}

/// [`base64url`] appended to `out`.
pub fn push_base64url(data: &[u8], out: &mut String) {
    out.reserve(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
}

pub fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = B64.iter().position(|&b| b == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    (bits < 6 && acc & ((1 << bits) - 1) == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_deterministic_bound_and_tamper_evident() {
        let key = LinkKey::from_bytes([7; KEY_LEN]);
        let link = "https://tracker.invalid/download.php?id=1&passkey=secret";
        let t = key.seal(3, link);
        assert_eq!(t, key.seal(3, link), "same release, same token");
        assert!(!t.contains("secret"));
        assert_eq!(key.open(3, &t).as_deref(), Some(link));
        assert_eq!(key.open(4, &t), None, "bound to its indexer");
        let mut bad = t.clone().into_bytes();
        bad[5] = if bad[5] == b'A' { b'B' } else { b'A' };
        assert_eq!(key.open(3, std::str::from_utf8(&bad).unwrap()), None);
        assert_eq!(LinkKey::from_bytes([8; KEY_LEN]).open(3, &t), None, "another key");
        assert_ne!(key.seal(3, "magnet:?xt=urn:btih:a"), key.seal(3, "magnet:?xt=urn:btih:b"));
    }

    #[test]
    fn base64url_round_trips() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64url_decode(&base64url(&data)).as_deref(), Some(&data[..]), "{n}");
        }
        assert_eq!(base64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url_decode("Zm9"), None, "leftover bits must be zero");
        assert_eq!(base64url_decode("Zm+v"), None);
    }
}
