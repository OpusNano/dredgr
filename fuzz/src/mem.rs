//! dredgr's `memcpy` and `memmove` bodies (`mem.rs`, the static x86_64 musl build's) against
//! `core::ptr::copy_nonoverlapping` and `core::ptr::copy`: the same bytes in the whole buffer,
//! for any length, alignment and overlap. The input's first six bytes give the length and the
//! two offsets (little-endian, each 16 bits), the rest is the buffer.

#[cfg(target_arch = "x86_64")]
#[path = "../../crates/dredgr-server/src/mem.rs"]
mod copies;

/// Panics when a copy differs from the standard library's.
#[cfg(target_arch = "x86_64")]
pub fn check(input: &[u8]) {
    let Some((head, buf)) = input.split_first_chunk::<6>() else { return };
    let field = |i: usize| usize::from(u16::from_le_bytes([head[i], head[i + 1]]));
    let n = field(0) % (buf.len() + 1);
    let (s, d) = (field(2) % (buf.len() - n + 1), field(4) % (buf.len() - n + 1));

    let mut ours = vec![0u8; buf.len()];
    let mut theirs = ours.clone();
    // SAFETY: `s + n` and `d + n` are at most the length of `buf`, `ours` and `theirs`, and the
    // buffers are apart.
    unsafe {
        copies::copy(ours.as_mut_ptr().add(d), buf.as_ptr().add(s), n);
        core::ptr::copy_nonoverlapping(buf.as_ptr().add(s), theirs.as_mut_ptr().add(d), n);
    }
    assert_eq!(ours, theirs, "copy of {n} bytes from {s} to {d}");

    let (mut ours, mut theirs) = (buf.to_vec(), buf.to_vec());
    // SAFETY: `s + n` and `d + n` are at most each buffer's length; the ranges may overlap.
    unsafe {
        let (o, t) = (ours.as_mut_ptr(), theirs.as_mut_ptr());
        copies::copy_overlapping(o.add(d), o.add(s), n);
        core::ptr::copy(t.add(s), t.add(d), n);
    }
    assert_eq!(ours, theirs, "overlapping copy of {n} bytes from {s} to {d}");
}

/// The copies are x86_64 code: elsewhere there is nothing to check.
#[cfg(not(target_arch = "x86_64"))]
pub fn check(_: &[u8]) {}
