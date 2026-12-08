//! The files of a zip archive (APPNOTE 6.3), enough for a Prowlarr backup: stored and deflated
//! entries, read through the central directory, each checked against its CRC-32. No ZIP64, no
//! encryption, no multi-disk archives: refused with the reason.

use crate::decode;

/// What is wrong with an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipError(pub String);

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a readable zip archive: {}", self.0)
    }
}

fn bad<T>(why: impl Into<String>) -> Result<T, ZipError> {
    Err(ZipError(why.into()))
}

// Checked: an offset from the archive near `u32::MAX` is past a 32-bit system's `usize`.
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// One file of the archive, as the central directory lists it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// 0 stored, 8 deflated.
    pub method: u16,
    crc: u32,
    packed: usize,
    /// Its size uncompressed, as the directory says ([`read`] refuses a file of another).
    pub size: usize,
    local: usize,
}

/// The archive's files in the order the central directory lists them.
pub fn entries(zip: &[u8]) -> Result<Vec<Entry>, ZipError> {
    const END: u32 = 0x0605_4b50;
    const CENTRAL: u32 = 0x0201_4b50;
    // The end record is the last 22 bytes plus a comment of up to 65535.
    let lowest = zip.len().saturating_sub(22 + 0xffff);
    let end = (lowest..=zip.len().saturating_sub(22)).rev().find(|&at| u32_at(zip, at) == Some(END));
    let Some(end) = end else { return bad("no end of central directory record") };
    let field = |off: usize| u16_at(zip, end + off).unwrap_or(0);
    if field(4) != 0 || field(6) != 0 || field(8) != field(10) {
        return bad("a multi-disk archive");
    }
    let count = usize::from(field(10));
    let (Some(dir_len), Some(dir_at)) = (u32_at(zip, end + 12), u32_at(zip, end + 16)) else {
        return bad("truncated end record");
    };
    if count == 0xffff || dir_at == u32::MAX || dir_len == u32::MAX {
        return bad("a ZIP64 archive");
    }
    let mut at = dir_at as usize;
    if at.checked_add(dir_len as usize).is_none_or(|e| e > end) {
        return bad("the central directory lies outside the archive");
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let h = |off: usize| u16_at(zip, at + off);
        let w = |off: usize| u32_at(zip, at + off);
        if w(0) != Some(CENTRAL) {
            return bad("a central directory entry without its signature");
        }
        let (
            Some(flags),
            Some(method),
            Some(crc),
            Some(packed),
            Some(size),
            Some(name_len),
            Some(extra_len),
            Some(comment_len),
            Some(local),
        ) = (h(8), h(10), w(16), w(20), w(24), h(28), h(30), h(32), w(42))
        else {
            return bad("a truncated central directory entry");
        };
        let name_at = at + 46;
        let Some(name) = zip.get(name_at..name_at + usize::from(name_len)) else {
            return bad("a truncated entry name");
        };
        let name = String::from_utf8_lossy(name).into_owned();
        if flags & 1 != 0 {
            return bad(format!("{name} is encrypted"));
        }
        if packed == u32::MAX || size == u32::MAX || local == u32::MAX {
            return bad(format!("{name} needs ZIP64"));
        }
        out.push(Entry { name, method, crc, packed: packed as usize, size: size as usize, local: local as usize });
        at = name_at + usize::from(name_len) + usize::from(extra_len) + usize::from(comment_len);
    }
    Ok(out)
}

/// One file's contents, its CRC-32 checked; at most `limit` bytes uncompressed.
pub fn read(zip: &[u8], e: &Entry, limit: usize) -> Result<Vec<u8>, ZipError> {
    const LOCAL: u32 = 0x0403_4b50;
    if u32_at(zip, e.local) != Some(LOCAL) {
        return bad(format!("{}: no local header where the directory says", e.name));
    }
    let (Some(name_len), Some(extra_len)) = (u16_at(zip, e.local + 26), u16_at(zip, e.local + 28)) else {
        return bad(format!("{}: truncated local header", e.name));
    };
    let at = e.local + 30 + usize::from(name_len) + usize::from(extra_len);
    let Some(packed) = zip.get(at..at.saturating_add(e.packed)) else {
        return bad(format!("{}: its data runs past the archive's end", e.name));
    };
    if e.size > limit {
        return bad(format!("{}: {} bytes, more than the {limit} allowed", e.name, e.size));
    }
    let data = match e.method {
        0 => packed.to_vec(),
        8 => decode::inflate_raw(packed, e.size).map_err(|why| ZipError(format!("{}: {why}", e.name)))?,
        m => return bad(format!("{}: compression method {m} (only stored and deflated are read)", e.name)),
    };
    if data.len() != e.size {
        return bad(format!("{}: {} bytes where the directory says {}", e.name, data.len(), e.size));
    }
    if decode::crc32(&data) != e.crc {
        return bad(format!("{}: its CRC-32 does not match", e.name));
    }
    Ok(data)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A one-file archive with the file stored, as `zip -0` writes it.
    pub(crate) fn stored(name: &str, data: &[u8]) -> Vec<u8> {
        archive(&[(name, data)])
    }

    /// An archive of these files, each stored, in this order.
    pub(crate) fn archive<D: AsRef<[u8]>>(files: &[(&str, D)]) -> Vec<u8> {
        let mut z = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let data = data.as_ref();
            let crc = decode::crc32(data);
            let n = name.len() as u16;
            let len = data.len() as u32;
            let local = z.len() as u32;
            z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            z.extend_from_slice(&crc.to_le_bytes());
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&n.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&n.to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let dir = z.len() as u32;
        let count = (files.len() as u16).to_le_bytes();
        z.extend_from_slice(&central);
        z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0, count[0], count[1], count[0], count[1]]);
        z.extend_from_slice(&(central.len() as u32).to_le_bytes());
        z.extend_from_slice(&dir.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z
    }

    #[test]
    fn reads_a_stored_file() {
        let z = stored("a.txt", b"hello");
        let e = entries(&z).expect("entries");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].name, "a.txt");
        assert_eq!(read(&z, &e[0], 100).expect("read"), b"hello");
        assert!(read(&z, &e[0], 4).is_err(), "over the limit");
    }

    /// A deflated file whose directory claims the most a four-byte size says short of ZIP64,
    /// read under the restore's limit (`u32::MAX as usize`): the inflater's cap plus its room
    /// overflowed a 32-bit system's `usize`. Its few real bytes are an honest size mismatch.
    #[test]
    fn a_deflated_file_claiming_four_gib_is_refused_by_its_size() {
        let mut z = stored("a.txt", &[&[1, 5, 0, 0xfa, 0xff][..], b"hello"].concat());
        let dir = u32_at(&z, z.len() - 6).unwrap() as usize;
        z[dir + 10] = 8;
        z[dir + 16..dir + 20].copy_from_slice(&decode::crc32(b"hello").to_le_bytes());
        z[dir + 24..dir + 28].copy_from_slice(&(u32::MAX - 1).to_le_bytes()); // u32::MAX: ZIP64
        let e = entries(&z).expect("entries");
        assert!(read(&z, &e[0], u32::MAX as usize).unwrap_err().0.contains("5 bytes where the directory says"));
        z[dir + 24..dir + 28].copy_from_slice(&5u32.to_le_bytes());
        let e = entries(&z).expect("entries");
        assert_eq!(read(&z, &e[0], u32::MAX as usize).expect("read"), b"hello");
    }

    /// A local header's offset at the top of the four-byte range is refused, not added past
    /// `usize` (a 32-bit system's).
    #[test]
    fn refuses_a_local_header_past_the_address_space() {
        let mut z = stored("a.txt", b"hello");
        let dir = u32_at(&z, z.len() - 6).unwrap() as usize;
        z[dir + 42..dir + 46].copy_from_slice(&0xffff_fffeu32.to_le_bytes());
        let e = entries(&z).expect("entries");
        assert!(read(&z, &e[0], 100).is_err());
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let z = stored("a.txt", b"hello");
        assert!(entries(b"hello world, not an archive at all").is_err(), "not a zip");
        assert!(entries(&z[..z.len() - 3]).is_err(), "cut short");
        let mut flipped = z.clone();
        let local_header = 30;
        flipped[local_header + 5] ^= 1;
        let e = entries(&flipped).expect("directory intact");
        assert!(read(&flipped, &e[0], 100).unwrap_err().0.contains("CRC-32"));
        let mut method = z.clone();
        let dir = u32_at(&z, z.len() - 6).unwrap() as usize;
        method[dir + 10] = 12;
        let e = entries(&method).expect("entries");
        assert!(read(&method, &e[0], 100).unwrap_err().0.contains("method 12"));
        let mut encrypted = z.clone();
        encrypted[dir + 8] = 1;
        assert!(entries(&encrypted).unwrap_err().0.contains("encrypted"));
    }
}
