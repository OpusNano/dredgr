//! Download links handed to the apps (D-011): opaque, so the site's link (and the passkey in it)
//! never appears in an app's logs or database, and deterministic, so the same release gets the
//! same link on every request (the apps compare links to find where an RSS sync left off;
//! Prowlarr 2.7.0's links change on every request, observed 2026-11-11).
//!
//! The token is AES-SIV (RFC 5297, deterministic authenticated encryption) of the site's link,
//! with the indexer id as associated data, under a key that is created on first start and kept
//! in the data directory. dredgr's own AES-SIV ([`Siv`], on the `aes` crate's block cipher;
//! D-417): what depends only on the key or the indexer is computed once a feed, not once a link,
//! and the tokens are byte for byte those of the `aes-siv` crate it replaced (checked against it
//! in the tests). Only dredgr can mint a token, a token only works for its indexer, and
//! a changed token is rejected. Unlike Prowlarr's links, they do not carry the API key: the token
//! itself is what the download route checks.
//!
//! A link that starts with the indexer's base URL is sealed without it (D-083): the plain text is
//! [`AFTER_BASE`] and the rest of the link, and the download route puts the indexer's base URL of
//! that moment back in front, so a changed address is followed by links handed out before the
//! change. Other links (magnets, other hosts) are sealed whole.

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
use dredgr_engine::release::ReleaseRef;

/// Key length of AES-SIV-128 (two AES-128 keys).
pub const KEY_LEN: usize = 32;

/// First byte of a token's plain text that holds only what follows the indexer's base URL. It
/// never occurs in UTF-8, so a whole link (always text) never starts with it.
pub const AFTER_BASE: u8 = 0xFF;

/// The site link inside a token.
#[derive(Debug, PartialEq, Eq)]
pub enum SiteLink {
    /// The whole link.
    Whole(String),
    /// What followed the indexer's base URL when the token was minted.
    AfterBase(String),
}

impl SiteLink {
    /// The link to fetch, with `base` (the indexer's base URL now) in front of an
    /// [`SiteLink::AfterBase`] rest.
    pub fn with_base(self, base: &str) -> String {
        match self {
            SiteLink::Whole(link) => link,
            SiteLink::AfterBase(rest) => {
                let mut link = String::with_capacity(base.len() + rest.len());
                link.push_str(base);
                link.push_str(&rest);
                link
            }
        }
    }
}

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

    /// The token for a site link of an indexer whose base URL is `base` (the part after `base`
    /// is sealed if the link starts with it, the whole link otherwise; `""` seals it whole).
    pub fn seal(&self, indexer: u32, base: &str, link: &str) -> String {
        let mut out = String::new();
        self.sealer().seal_into(indexer, base, link, &mut out);
        out
    }

    /// A sealer for many links (a feed's): the cipher's MAC key is set up once, not per link
    /// (measured: setting it up was about a third of sealing a link).
    pub fn sealer(&self) -> Sealer {
        Sealer { siv: Siv::new(&self.0), ad: None, buf: Vec::new() }
    }

    /// The site link inside a token, if the token is one this key minted for this indexer.
    pub fn open(&self, indexer: u32, token: &str) -> Option<SiteLink> {
        let mut plain = base64url_decode(token)?;
        let siv = Siv::new(&self.0);
        siv.open(siv.ad(indexer), &mut plain)?;
        if plain.first() == Some(&AFTER_BASE) {
            plain.remove(0);
            String::from_utf8(plain).ok().map(SiteLink::AfterBase)
        } else {
            String::from_utf8(plain).ok().map(SiteLink::Whole)
        }
    }
}

/// Seals links with one cipher instance; see [`LinkKey::sealer`].
pub struct Sealer {
    siv: Siv,
    /// The last indexer sealed for and its associated data's part of S2V ([`Siv::ad`]).
    ad: Option<(u32, u128)>,
    buf: Vec<u8>,
}

impl Sealer {
    /// Append the token for a site link of an indexer whose base URL is `base`
    /// ([`LinkKey::seal`]) to `out`.
    pub fn seal_into(&mut self, indexer: u32, base: &str, link: &str, out: &mut String) {
        let ad = match self.ad {
            Some((i, ad)) if i == indexer => ad,
            _ => {
                let ad = self.siv.ad(indexer);
                self.ad = Some((indexer, ad));
                ad
            }
        };
        // The synthetic IV first, then the link in place.
        self.buf.clear();
        self.buf.extend_from_slice(&[0; 16]);
        match link.strip_prefix(base) {
            Some(rest) if !base.is_empty() => {
                self.buf.push(AFTER_BASE);
                self.buf.extend_from_slice(rest.as_bytes());
            }
            _ => self.buf.extend_from_slice(link.as_bytes()),
        }
        self.siv.seal(ad, &mut self.buf);
        push_base64url(&self.buf, out);
    }
}

/// AES-SIV with AES-128 (RFC 5297, `AEAD_AES_SIV_CMAC_256`) for one key, with one header (the
/// indexer id, 4 bytes big-endian) and no nonce, as the tokens have always been sealed. Blocks
/// are 128-bit big-endian numbers, so XOR and doubling are plain integer operations.
struct Siv {
    /// K1, the S2V (CMAC) key.
    mac: Aes128,
    /// K2, the CTR key.
    ctr: Aes128,
    /// CMAC's subkeys of K1: the complete last block's and the padded one's.
    k1: u128,
    k2: u128,
    /// S2V's first step, `dbl(CMAC(K1, <zero>))`.
    zero: u128,
}

/// Doubling in GF(2^128) (RFC 5297 2.3), without a branch on the (secret) top bit.
fn dbl(x: u128) -> u128 {
    (x << 1) ^ ((x >> 127) * 0x87)
}

/// A block of up to 16 bytes as a number, padded on the right with zeros.
fn load(b: &[u8]) -> u128 {
    let mut a = [0u8; 16];
    a[..b.len()].copy_from_slice(b);
    u128::from_be_bytes(a)
}

/// `d`'s last `n` bytes (1 to 16) at the top of a block, the rest zero: what of D ("xorend") falls
/// in a last block of `n` bytes.
fn tail_bytes(d: u128, n: usize) -> u128 {
    d << (8 * (16 - n))
}

impl Siv {
    fn new(key: &[u8; KEY_LEN]) -> Siv {
        let (k_mac, k_ctr) = key.split_at(16);
        let mac = Aes128::new_from_slice(k_mac).expect("16 bytes");
        let ctr = Aes128::new_from_slice(k_ctr).expect("16 bytes");
        let k1 = dbl(encrypt(&mac, 0));
        let k2 = dbl(k1);
        // CMAC of one complete block: the block XOR K1, encrypted.
        let zero = dbl(encrypt(&mac, k1));
        Siv { mac, ctr, k1, k2, zero }
    }

    /// S2V up to the last string for the header `indexer`: `dbl(CMAC(<zero>)) XOR CMAC(header)`
    /// (the 4-byte header is a padded last block: XOR K2).
    fn ad(&self, indexer: u32) -> u128 {
        let header = u128::from(indexer) << 96 | 1 << 95;
        self.zero ^ encrypt(&self.mac, header ^ self.k2)
    }

    /// The synthetic IV of `plain` after the header's `ad` (RFC 5297 2.4, the last string).
    fn s2v(&self, ad: u128, plain: &[u8]) -> u128 {
        let n = plain.len();
        if n < 16 {
            // T = dbl(D) XOR pad(plain), one complete block.
            let mut padded = [0u8; 16];
            padded[..n].copy_from_slice(plain);
            padded[n] = 0x80;
            return encrypt(&self.mac, dbl(ad) ^ u128::from_be_bytes(padded) ^ self.k1);
        }
        // T = plain XOR D on its last 16 bytes ("xorend"), then CMAC(T).
        let blocks = n.div_ceil(16);
        let end = n - 16;
        let mut x = 0u128;
        for j in 0..blocks - 1 {
            let mut m = u128::from_be_bytes(plain[16 * j..16 * j + 16].try_into().expect("16 bytes"));
            // D starts within this block when the last block is incomplete.
            if 16 * j + 16 > end {
                m ^= ad >> (8 * (end - 16 * j));
            }
            x = encrypt(&self.mac, x ^ m);
        }
        let start = 16 * (blocks - 1);
        let rest = n - start;
        let mut m = load(&plain[start..]);
        // D's last `rest` bytes are in this block.
        m ^= tail_bytes(ad, rest);
        if rest == 16 {
            m ^= self.k1;
        } else {
            m ^= 0x80 << (8 * (15 - rest)) ^ self.k2;
        }
        encrypt(&self.mac, x ^ m)
    }

    /// XOR `data` with the CTR key stream from the synthetic IV `v` (bits 63 and 31 cleared).
    fn ctr(&self, v: u128, data: &mut [u8]) {
        let q = v & !(1 << 63 | 1 << 31);
        let mut counter = 0u128;
        for chunk in data.chunks_mut(16 * 8) {
            let mut stream = [aes::Block::default(); 8];
            let k = chunk.len().div_ceil(16);
            for b in &mut stream[..k] {
                *b = q.wrapping_add(counter).to_be_bytes().into();
                counter += 1;
            }
            self.ctr.encrypt_blocks(&mut stream[..k]);
            for (d, s) in chunk.chunks_mut(16).zip(&stream) {
                d.iter_mut().zip(s.iter()).for_each(|(d, s)| *d ^= s);
            }
        }
    }

    /// Seal `buf[16..]` in place, the synthetic IV written into `buf[..16]`.
    fn seal(&self, ad: u128, buf: &mut [u8]) {
        let (iv, plain) = buf.split_at_mut(16);
        let v = self.s2v(ad, plain);
        self.ctr(v, plain);
        iv.copy_from_slice(&v.to_be_bytes());
    }

    /// Open `sealed` (synthetic IV, then the text) in place: the plain text left in it, or
    /// `None` if it is not one this key sealed under this header.
    fn open(&self, ad: u128, sealed: &mut Vec<u8>) -> Option<()> {
        let v = u128::from_be_bytes(sealed.get(..16)?.try_into().expect("16 bytes"));
        self.ctr(v, &mut sealed[16..]);
        // One comparison of the whole tag, not byte by byte.
        let ok = self.s2v(ad, &sealed[16..]) ^ v == 0;
        sealed.drain(..16);
        ok.then_some(())
    }
}

fn encrypt(cipher: &Aes128, x: u128) -> u128 {
    let mut b = aes::Block::from(x.to_be_bytes());
    cipher.encrypt_block(&mut b);
    u128::from_be_bytes(b.into())
}

/// The key of the download links Prowlarr minted (R9, D-290), from its `Config` table's
/// `downloadprotectionkey` (in its backup), so that the links the apps still hold after the
/// switch (a release waiting in a delay profile, the interactive-search cache) are served. A
/// Prowlarr link's `link` is base64url (no padding) of the base64 text of a 16-byte IV and the
/// AES-CBC (PKCS#7) encryption of the site's link under the key's UTF-8 bytes; read in
/// Prowlarr's `ProtectionService`, checked against its recorded links. There is no MAC: a link
/// can be altered, so the download route takes one only with the API key, as Prowlarr does.
pub struct ProwlarrLinks(aes::Aes256);

impl std::fmt::Debug for ProwlarrLinks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProwlarrLinks(..)")
    }
}

impl ProwlarrLinks {
    /// The key as Prowlarr stores it: 32 characters (it makes them, a GUID's hex digits) are
    /// AES-256's 32 bytes; anything else is not a key Prowlarr made.
    pub fn new(key: &str) -> Option<ProwlarrLinks> {
        use aes::cipher::KeyInit as _;
        aes::Aes256::new_from_slice(key.as_bytes()).ok().map(ProwlarrLinks)
    }

    /// The site's link inside a `link` value Prowlarr minted with this key; `None` for any
    /// other value (another key's, altered, not Prowlarr's form).
    pub fn open(&self, link: &str) -> Option<String> {
        use aes::cipher::BlockCipherDecrypt as _;
        let text = base64url_decode(link.trim_end_matches('='))?;
        // Prowlarr turns spaces back into `+` (a query decoded once too often) before reading.
        let text = String::from_utf8(text).ok()?.replace(' ', "+");
        let raw = dredgr_engine::filter::base64_decode(&text)?;
        if raw.len() < 32 || !raw.len().is_multiple_of(16) {
            return None;
        }
        let (iv, sealed) = raw.split_at(16);
        let mut plain = Vec::with_capacity(sealed.len());
        let mut before = iv;
        for block in sealed.as_chunks::<16>().0 {
            let mut b = aes::Block::from(*block);
            self.0.decrypt_block(&mut b);
            plain.extend(b.iter().zip(before).map(|(x, y)| x ^ y));
            before = block;
        }
        let pad = usize::from(*plain.last()?);
        if !(1..=16).contains(&pad) || plain[plain.len() - pad..].iter().any(|&b| usize::from(b) != pad) {
            return None;
        }
        plain.truncate(plain.len() - pad);
        String::from_utf8(plain).ok()
    }
}

#[cfg(test)]
impl ProwlarrLinks {
    /// A `link` value as Prowlarr mints it ([`ProwlarrLinks::open`]'s form), with the IV given.
    pub(crate) fn seal(&self, iv: [u8; 16], site: &str) -> String {
        use aes::cipher::BlockCipherEncrypt as _;
        let mut plain = site.as_bytes().to_vec();
        let pad = 16 - plain.len() % 16;
        plain.extend(std::iter::repeat_n(pad as u8, pad));
        let mut raw = iv.to_vec();
        for block in plain.as_chunks::<16>().0 {
            let before = &raw[raw.len() - 16..];
            let mut b = aes::Block::from(*block);
            b.iter_mut().zip(before).for_each(|(x, y)| *x ^= y);
            self.0.encrypt_block(&mut b);
            raw.extend_from_slice(&b);
        }
        base64url(dredgr_engine::filter::base64_encode(&raw).as_bytes())
    }
}

/// The download links of one feed, `{base}?link={token}&file={title}` (D-043), written as XML
/// text: escaped once here so that the feed copies a link into its `link` element and its
/// `enclosure` attribute as it is ([`crate::torznab::write_feed`]). The token (base64url) and the
/// URL-encoded title never need escaping; only the base, once per feed, and the `&` between them.
pub struct FeedLinks<'a> {
    /// `{base}?link=`, escaped.
    base: String,
    indexer: u32,
    /// The indexer's base URL, left out of the links that start with it.
    site_base: &'a str,
    /// The indexer's `prefer_magnet_url` option: a release's magnet before its download link.
    prefer_magnet: bool,
    sealer: Sealer,
    /// Between the token and the title: `&amp;` in XML text, `&` in plain text ([`Self::plain`]).
    amp: &'static str,
}

impl<'a> FeedLinks<'a> {
    /// Links to `base` (`http://{host}{url base}/{id}/download`) for releases of `indexer`,
    /// whose base URL is `site_base`; to a release's magnet rather than its file when
    /// `prefer_magnet` (the indexer's option; Prowlarr's, observed: `cargo xt compare options`).
    pub fn new(key: &LinkKey, base: &str, indexer: u32, site_base: &'a str, prefer_magnet: bool) -> FeedLinks<'a> {
        let mut escaped = String::with_capacity(base.len() + 6);
        crate::torznab::push_attr(&mut escaped, base);
        escaped.push_str("?link=");
        FeedLinks { base: escaped, indexer, site_base, prefer_magnet, sealer: key.sealer(), amp: "&amp;" }
    }

    /// The same links as plain text, unescaped (the aggregate search's JSON, `native::search`).
    pub fn plain(key: &LinkKey, base: &str, indexer: u32, site_base: &'a str, prefer_magnet: bool) -> FeedLinks<'a> {
        FeedLinks { base: format!("{base}?link="), indexer, site_base, prefer_magnet, sealer: key.sealer(), amp: "&" }
    }

    /// Append a release's link to `out`, escaped as XML text (unless [`Self::plain`]); nothing for a release with neither
    /// a download nor a magnet link. The download link first, or the magnet when the indexer
    /// prefers magnets; the other when the release has only that.
    pub fn write(&mut self, r: &ReleaseRef<'_>, out: &mut String) {
        let site_link = if self.prefer_magnet { r.magnet().or(r.download()) } else { r.download().or(r.magnet()) };
        if let Some(site_link) = site_link {
            out.push_str(&self.base);
            self.sealer.seal_into(self.indexer, self.site_base, site_link, out);
            out.push_str(self.amp);
            out.push_str("file=");
            dredgr_engine::filter::push_url_encoded(r.title(), out);
        }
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

/// Random bytes from the operating system: the `getrandom` system call, which needs no device
/// file (a bare container or chroot may have no `/dev`), `/dev/urandom` only on a kernel without
/// it (before 3.17).
#[cfg(target_os = "linux")]
pub fn random_bytes(buf: &mut [u8]) -> std::io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let rest = &mut buf[filled..];
        // SAFETY: the pointer and length are those of `rest`, which the call writes at most.
        let n = unsafe { libc::getrandom(rest.as_mut_ptr().cast(), rest.len(), 0) };
        if n >= 0 {
            filled += n as usize;
            continue;
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => {}
            Some(libc::ENOSYS) => return urandom(rest),
            _ => return Err(std::io::Error::other(format!("the system's random source: {e}"))),
        }
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
pub fn random_bytes(buf: &mut [u8]) -> std::io::Result<()> {
    urandom(buf)
}

/// Random bytes from the operating system (Windows: ring's, the system's preferred generator).
#[cfg(windows)]
pub fn random_bytes(buf: &mut [u8]) -> std::io::Result<()> {
    use ring::rand::SecureRandom as _;
    ring::rand::SystemRandom::new().fill(buf).map_err(|_| std::io::Error::other("the system's random source failed"))
}

#[cfg(unix)]
fn urandom(buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read as _;
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).map_err(|e| std::io::Error::other(format!("/dev/urandom: {e}")))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 with the URL alphabet and no padding, so a token needs no escaping in a query.
pub fn base64url(data: &[u8]) -> String {
    let mut out = String::new();
    push_base64url(data, &mut out);
    out
}

/// [`base64url`] appended to `out`. Four characters are made per three bytes and handed to `out`
/// in pieces of up to 128 (pushing them one by one was a quarter of sealing a link).
pub fn push_base64url(data: &[u8], out: &mut String) {
    let sym = |v: u32, shift: u32| B64[(v >> shift) as usize & 63];
    out.reserve(data.len().div_ceil(3) * 4);
    let mut buf = [0u8; 128];
    let mut n = 0;
    let (chunks, rest) = data.as_chunks::<3>();
    for c in chunks {
        let v = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        buf[n..n + 4].copy_from_slice(&[sym(v, 18), sym(v, 12), sym(v, 6), sym(v, 0)]);
        n += 4;
        if n == buf.len() {
            out.push_str(ascii(&buf));
            n = 0;
        }
    }
    match *rest {
        [a] => {
            let v = u32::from(a) << 16;
            buf[n..n + 2].copy_from_slice(&[sym(v, 18), sym(v, 12)]);
            n += 2;
        }
        [a, b] => {
            let v = (u32::from(a) << 16) | (u32::from(b) << 8);
            buf[n..n + 3].copy_from_slice(&[sym(v, 18), sym(v, 12), sym(v, 6)]);
            n += 3;
        }
        _ => {}
    }
    out.push_str(ascii(&buf[..n]));
}

fn ascii(b: &[u8]) -> &str {
    std::str::from_utf8(b).expect("the base64url alphabet is ASCII")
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
    fn the_key_is_random_made_once_and_kept() {
        let (mut a, mut b) = ([0u8; 4096], [0u8; 4096]);
        random_bytes(&mut a).expect("random");
        random_bytes(&mut b).expect("random");
        assert_ne!(a, b);
        assert!(a.chunks(32).chain(b.chunks(32)).all(|c| c != [0; 32]), "every part of the buffer filled");
        let d = std::env::temp_dir().join(format!("dredgr-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("data").join("link.key");
        let made = LinkKey::load_or_create(&path).expect("made");
        assert_eq!(std::fs::read(&path).expect("written"), made.0);
        assert_eq!(LinkKey::load_or_create(&path).expect("read").0, made.0);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).expect("file").permissions()) & 0o777, 0o600);
        std::fs::remove_dir_all(&d).expect("cleaned up");
    }

    #[test]
    fn tokens_are_deterministic_bound_and_tamper_evident() {
        let key = LinkKey::from_bytes([7; KEY_LEN]);
        let link = "https://tracker.invalid/download.php?id=1&passkey=secret";
        // Whole (another base) and after the base: both kinds behave the same.
        for base in ["https://mirror.invalid/", "https://tracker.invalid/"] {
            let t = key.seal(3, base, link);
            assert_eq!(t, key.seal(3, base, link), "same release, same token");
            assert!(!t.contains("secret"));
            assert_eq!(key.open(3, &t).map(|l| l.with_base(base)).as_deref(), Some(link));
            assert_eq!(key.open(4, &t), None, "bound to its indexer");
            let mut bad = t.clone().into_bytes();
            bad[5] = if bad[5] == b'A' { b'B' } else { b'A' };
            assert_eq!(key.open(3, std::str::from_utf8(&bad).unwrap()), None);
            assert_eq!(LinkKey::from_bytes([8; KEY_LEN]).open(3, &t), None, "another key");
        }
        let base = "https://tracker.invalid/";
        assert_ne!(key.seal(3, base, "magnet:?xt=urn:btih:a"), key.seal(3, base, "magnet:?xt=urn:btih:b"));
    }

    /// A link Prowlarr minted (recorded: `verify/golden/prowlarr-2.7.0.5723/feed/
    /// probeenc1255bytes-enc-keyword.json`; the key from that rig Prowlarr's `Config` table,
    /// loopback only) opens to the site's link; another key, an altered link, a link of dredgr's
    /// own and a key Prowlarr does not make open nothing (D-290).
    #[test]
    fn prowlarrs_links_open_with_its_key() {
        const KEY: &str = "18b401d57d3b46f5a533c78e2ff7904b";
        const LINK: &str = "VzlDMTRRL1lIam00dmJtQ3cvVlhxY25YRjcvYnRxdDdnNUFCeXJLSnN5OEVUL3ZscE50RVFTOEJZLzFMSnhjWHdEM1RPdlN3TGNTTjJNcjloTmd6V25wb0FvbkNoUHQ1ZitGQS9xR29xYUQ1dDdFdzRkNUVvY29QZmJ1TnZNelA";
        let site = "http://127.0.8.106:18100/site/probeenc1255bytes/probe/bytes/dl.php?id=1";
        let key = ProwlarrLinks::new(KEY).expect("Prowlarr's key");
        assert_eq!(key.open(LINK).as_deref(), Some(site));
        assert_eq!(key.open(&format!("{LINK}=")).as_deref(), Some(site), "padded");
        assert_eq!(ProwlarrLinks::new("28b401d57d3b46f5a533c78e2ff7904b").expect("key").open(LINK), None, "another key");
        // The inner text with a space where Prowlarr's reader puts back a `+`.
        let inner = String::from_utf8(base64url_decode(LINK).expect("outer")).expect("text");
        assert!(inner.contains('+'));
        // The tests' sealer mints Prowlarr's own link from the same IV.
        let iv: [u8; 16] = dredgr_engine::filter::base64_decode(&inner).expect("inner")[..16].try_into().expect("IV");
        assert_eq!(key.seal(iv, site), LINK);
        assert_eq!(key.open(&base64url(inner.replace('+', " ").as_bytes())).as_deref(), Some(site));
        // Altered: the last block's padding no longer reads; a block cut off; not base64.
        let mut raw = dredgr_engine::filter::base64_decode(&inner).expect("inner");
        *raw.last_mut().expect("bytes") ^= 1;
        assert_eq!(key.open(&base64url(dredgr_engine::filter::base64_encode(&raw).as_bytes())), None);
        raw.truncate(raw.len() - 1);
        assert_eq!(key.open(&base64url(dredgr_engine::filter::base64_encode(&raw).as_bytes())), None);
        assert_eq!(key.open(&base64url(dredgr_engine::filter::base64_encode(&raw[..16]).as_bytes())), None, "an IV alone");
        assert_eq!(key.open("not base64!"), None);
        assert_eq!(key.open(&LinkKey::from_bytes([7; KEY_LEN]).seal(3, "", site)), None, "dredgr's own token");
        assert!(ProwlarrLinks::new("").is_none() && ProwlarrLinks::new(&KEY[..31]).is_none() && ProwlarrLinks::new(&format!("{KEY}0")).is_none());
        assert_eq!(format!("{key:?}"), "ProwlarrLinks(..)");
    }

    /// A link under the indexer's base URL is sealed without it and opens under the base of the
    /// moment; any other link opens as it was, whatever the base is now.
    #[test]
    fn links_under_the_base_follow_a_changed_base() {
        let key = LinkKey::from_bytes([7; KEY_LEN]);
        let base = "http://tracker.invalid/sub/";
        let moved = "https://mirror.invalid/";
        let cases = [
            ("http://tracker.invalid/sub/dl.php?id=1&passkey=secret", Some("dl.php?id=1&passkey=secret")),
            ("http://tracker.invalid/sub/", Some("")),
            // Not under the base: another directory, another host that shares a prefix, a magnet.
            ("http://tracker.invalid/other/dl.php?id=1", None),
            ("http://tracker.invalid/subway/dl.php", None),
            ("http://tracker.invalid.evil/sub/dl.php", None),
            ("magnet:?xt=urn:btih:a&dn=b", None),
        ];
        for (link, rest) in cases {
            let t = key.seal(3, base, link);
            let opened = key.open(3, &t).unwrap();
            match rest {
                Some(rest) => {
                    assert_eq!(opened, SiteLink::AfterBase(rest.to_string()), "{link}");
                    // Shorter than the whole link sealed: the base is not in the token.
                    assert!(t.len() < key.seal(3, "", link).len(), "{link}");
                    assert_eq!(key.open(3, &t).unwrap().with_base(base), link);
                    assert_eq!(opened.with_base(moved), format!("{moved}{rest}"), "the new base is followed");
                }
                None => {
                    assert_eq!(opened, SiteLink::Whole(link.to_string()), "{link}");
                    assert_eq!(t, key.seal(3, "", link), "sealed whole, as without a base");
                    assert_eq!(opened.with_base(moved), link, "a whole link ignores the base");
                }
            }
            assert_eq!(key.open(4, &t), None, "bound to its indexer");
        }
        // The mark is not text: no whole link can be read as a rest, even one that starts with
        // the character U+00FF or a control byte.
        for link in ["\u{ff}http://x/", "\0http://x/"] {
            assert_eq!(key.open(3, &key.seal(3, base, link)), Some(SiteLink::Whole(link.to_string())));
        }
    }

    #[test]
    fn base64url_round_trips() {
        // Past 96 bytes the encoder hands its output over in more than one piece.
        for n in 0usize..300 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            let text = base64url(&data);
            assert_eq!(text.len(), (n * 8).div_ceil(6), "{n}");
            assert_eq!(base64url_decode(&text).as_deref(), Some(&data[..]), "{n}");
            let mut appended = String::from("x");
            push_base64url(&data, &mut appended);
            assert_eq!(appended[1..], text, "{n}");
        }
        assert_eq!(base64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url_decode("Zm9"), None, "leftover bits must be zero");
        assert_eq!(base64url_decode("Zm+v"), None);
    }

    /// A feed's link is the site link sealed into `/download?link=...&file=...`, escaped once so
    /// it reads the same as element text and as an attribute value; the magnet before the file
    /// only when the indexer prefers magnets.
    /// The tokens are the `aes-siv` crate's (the one they were sealed with before D-417) for every
    /// length around the block edges and beyond the CTR's 8-block runs, both plain-text forms,
    /// several keys and indexers (the sealer's cached header changes between links), and the crate's
    /// tokens open; an altered tag or text, another indexer or key opens nothing.
    #[test]
    fn tokens_are_the_aes_siv_crates() {
        use aes_siv::KeyInit as _;
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for k in 0..4 {
            let mut bytes = [0u8; KEY_LEN];
            bytes.iter_mut().for_each(|b| *b = next() as u8);
            if k == 0 {
                bytes = [0xFF; KEY_LEN];
            }
            let key = LinkKey::from_bytes(bytes);
            let mut sealer = key.sealer();
            let mut theirs = aes_siv::siv::Aes128Siv::new((&bytes).into());
            for n in (0..=160).chain([255, 256, 257, 511, 1000, 4096]) {
                let link: String = (0..n).map(|_| char::from(b'!' + (next() % 94) as u8)).collect();
                for indexer in [0, 1, 3, u32::MAX, (next() >> 32) as u32] {
                    for base in ["", "http://site.invalid/"] {
                        let link = format!("{base}{link}");
                        let mut plain = if base.is_empty() { Vec::new() } else { vec![AFTER_BASE] };
                        plain.extend_from_slice(&link.as_bytes()[base.len()..]);
                        let mut sealed = plain.clone();
                        theirs.encrypt_in_place([indexer.to_be_bytes()], &mut sealed).unwrap();
                        let mut ours = String::new();
                        sealer.seal_into(indexer, base, &link, &mut ours);
                        assert_eq!(ours, base64url(&sealed), "key {k}, {n} bytes, indexer {indexer}, base {base:?}");
                        assert_eq!(key.open(indexer, &ours).map(|l| l.with_base(base)).as_deref(), Some(link.as_str()));
                        assert_eq!(key.open(indexer.wrapping_add(1), &ours), None);
                        for at in [0, 15, 16.min(sealed.len() - 1), sealed.len() - 1] {
                            let mut bad = sealed.clone();
                            bad[at] ^= 1 << (next() % 8);
                            assert_eq!(key.open(indexer, &base64url(&bad)), None, "byte {at} altered");
                        }
                    }
                }
            }
            assert_eq!(LinkKey::from_bytes([1; KEY_LEN]).open(0, &key.seal(0, "", "x")), None);
        }
        assert_eq!(LinkKey::from_bytes([1; KEY_LEN]).open(0, "AAAA"), None, "shorter than a tag");
    }

    #[test]
    fn feed_links_are_escaped_links() {
        use dredgr_engine::release::{Release, Releases};
        let key = LinkKey::from_bytes([7; KEY_LEN]);
        let mut releases = Releases::default();
        for (title, download, magnet) in [
            ("Show & Co <1080p> \"x\"", Some("https://tracker.invalid/dl.php?id=1&passkey=secret"), None),
            ("Magnet.Only", None, Some("magnet:?xt=urn:btih:a&dn=b")),
            ("Both", Some("https://tracker.invalid/dl.php?id=2"), Some("magnet:?xt=urn:btih:c&dn=d")),
            ("No.Link", None, None),
        ] {
            releases.push(&Release { title: title.into(), download: download.map(Into::into), magnet: magnet.map(Into::into), ..Release::default() });
        }
        let base = "http://host:9696/a&b\"c/3/download";
        let site_base = "https://tracker.invalid/";
        for prefer_magnet in [false, true] {
            let mut links = FeedLinks::new(&key, base, 3, site_base, prefer_magnet);
            for r in releases.iter() {
                let mut written = String::new();
                links.write(&r, &mut written);
                let site = match (r.download(), r.magnet()) {
                    (Some(_), Some(m)) if prefer_magnet => m,
                    (Some(d), _) => d,
                    (None, Some(m)) => m,
                    (None, None) => {
                        assert_eq!(written, "");
                        continue;
                    }
                };
                let raw = format!("{base}?link={}&file={}", key.seal(3, site_base, site), dredgr_engine::filter::url_encode(r.title()));
                let mut attr = String::new();
                crate::torznab::push_attr(&mut attr, &raw);
                assert_eq!(written, attr, "{} (prefer magnet {prefer_magnet})", r.title());
                let mut text = String::new();
                crate::torznab::push_text(&mut text, &raw);
                // Element text leaves `"` as it is; the only difference allowed is that one.
                assert_eq!(written.replace("&quot;", "\""), text);
            }
        }
    }
}
