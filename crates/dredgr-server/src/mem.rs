//! `memcpy` and `memmove` for the static x86_64 musl build (MU-b, D-310).
//!
//! musl's own copy the bytes before an 8-byte boundary and after the last whole word one at a
//! time and start `rep movsq` for every copy, however short: in the fan-out (D1) its `memcpy`
//! took 10.7 to 15.6% of the server's cycles against glibc's 4.6%. Rust copies many short
//! pieces (strings, moved values), so these copy up to 64 bytes with two to four overlapping
//! loads and stores and longer ones with `rep movsq` and one overlapping word for the tail.
//! Defined here, the linker takes them instead of the C library's (an archive member is only
//! pulled in for a symbol still undefined; musl's `memmove` would pull its `memcpy` in, so both
//! are replaced). Every other build uses its C library's.

use core::arch::asm;
#[cfg(target_env = "musl")]
use core::ffi::c_void;
use core::ptr::{read_unaligned as load, write_unaligned as store};

/// Copies `n` <= 64 bytes; every load happens before any store, so the ranges may overlap.
///
/// # Safety
/// `s` readable and `d` writable for `n` bytes.
#[inline(always)]
unsafe fn short(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: each load and store lies within the first and last `n` bytes of `s` and `d`.
    unsafe {
        if n >= 32 {
            let (a, b) = (load(s as *const u128), load(s.add(16) as *const u128));
            let (c, e) = (load(s.add(n - 32) as *const u128), load(s.add(n - 16) as *const u128));
            store(d as *mut u128, a);
            store(d.add(16) as *mut u128, b);
            store(d.add(n - 32) as *mut u128, c);
            store(d.add(n - 16) as *mut u128, e);
        } else if n >= 16 {
            let (a, b) = (load(s as *const u128), load(s.add(n - 16) as *const u128));
            store(d as *mut u128, a);
            store(d.add(n - 16) as *mut u128, b);
        } else if n >= 8 {
            let (a, b) = (load(s as *const u64), load(s.add(n - 8) as *const u64));
            store(d as *mut u64, a);
            store(d.add(n - 8) as *mut u64, b);
        } else if n >= 4 {
            let (a, b) = (load(s as *const u32), load(s.add(n - 4) as *const u32));
            store(d as *mut u32, a);
            store(d.add(n - 4) as *mut u32, b);
        } else if n >= 2 {
            let (a, b) = (load(s as *const u16), load(s.add(n - 2) as *const u16));
            store(d as *mut u16, a);
            store(d.add(n - 2) as *mut u16, b);
        } else if n == 1 {
            *d = *s;
        }
    }
}

/// Copies `n` > 64 bytes front to back: whole words by `rep movsq`, the last 8 bytes from a
/// word loaded first. Right for overlapping ranges with `d` before `s` too (each word is read
/// before the stores reach it; the tail was read before any store).
///
/// # Safety
/// `s` readable and `d` writable for `n` bytes, `n` > 64.
#[inline(always)]
unsafe fn long_forward(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: the tail word is the last 8 of the `n` bytes; `rep movsq` copies `n / 8` words from
    // the start; the direction flag is clear by the ABI.
    unsafe {
        let tail = load(s.add(n - 8) as *const u64);
        asm!("rep movsq", inout("rcx") n / 8 => _, inout("rdi") d => _, inout("rsi") s => _, options(nostack, preserves_flags));
        store(d.add(n - 8) as *mut u64, tail);
    }
}

/// Copies `n` > 64 bytes back to front, for overlapping ranges with `d` after `s`: whole words
/// from the end by `rep movsq` with the direction flag set, the first 8 bytes from a word loaded
/// first.
///
/// # Safety
/// `s` readable and `d` writable for `n` bytes, `n` > 64.
#[inline(always)]
unsafe fn long_backward(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: the words copied are the `n / 8` ending at byte `n`; the bytes before them (fewer
    // than 8) lie in the head word; the direction flag is cleared again before returning.
    unsafe {
        let head = load(s as *const u64);
        asm!("std", "rep movsq", "cld", inout("rcx") n / 8 => _, inout("rdi") d.add(n - 8) => _, inout("rsi") s.add(n - 8) => _, options(nostack));
        store(d as *mut u64, head);
    }
}

/// `memcpy`'s work: `n` bytes from `s` to `d`, the ranges apart.
///
/// # Safety
/// As `memcpy`.
#[inline(always)]
pub unsafe fn copy(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: the caller's.
    unsafe {
        if n <= 64 {
            short(d, s, n);
        } else {
            long_forward(d, s, n);
        }
    }
}

/// `memmove`'s work: `n` bytes from `s` to `d`, the ranges possibly overlapping.
///
/// # Safety
/// As `memmove`.
#[inline(always)]
pub unsafe fn copy_overlapping(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: the caller's; front to back unless `d` lies inside `s`'s range after its start.
    unsafe {
        if n <= 64 {
            short(d, s, n);
        } else if (d as usize).wrapping_sub(s as usize) >= n {
            long_forward(d, s, n);
        } else {
            long_backward(d, s, n);
        }
    }
}

/// The C library's `memcpy`, replaced in the static x86_64 musl build.
///
/// # Safety
/// As C's `memcpy`.
#[cfg(target_env = "musl")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void {
    // SAFETY: the caller's.
    unsafe { copy(d.cast(), s.cast(), n) };
    d
}

/// The C library's `memmove`, replaced in the static x86_64 musl build.
///
/// # Safety
/// As C's `memmove`.
#[cfg(target_env = "musl")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void {
    // SAFETY: the caller's.
    unsafe { copy_overlapping(d.cast(), s.cast(), n) };
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buffer of distinct-looking bytes (no two neighbours equal, period 251).
    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 % 251) as u8 + 1).collect()
    }

    /// Every length to 300 (all short cases, the word tails of the long ones) at every source
    /// and destination offset within 16 bytes: exactly those bytes copied, none around them.
    #[test]
    fn copies_every_length_and_alignment() {
        for n in 0..=300 {
            for so in 0..16 {
                for doff in 0..16 {
                    let src = pattern(n + 32);
                    let mut dst = vec![0u8; n + 32];
                    // SAFETY: both buffers hold `n` bytes from the offsets (offsets < 16 < 32).
                    unsafe { copy(dst.as_mut_ptr().add(doff), src.as_ptr().add(so), n) };
                    assert!(dst[..doff].iter().all(|&b| b == 0), "before, n {n} so {so} do {doff}");
                    assert_eq!(&dst[doff..doff + n], &src[so..so + n], "n {n} so {so} do {doff}");
                    assert!(dst[doff + n..].iter().all(|&b| b == 0), "after, n {n} so {so} do {doff}");
                }
            }
        }
    }

    /// Overlapping moves in both directions, every distance to 80 bytes either way, every length
    /// to 300: the result is what a move through a separate buffer gives.
    #[test]
    fn moves_overlapping_ranges_either_way() {
        for n in 0..=300 {
            for shift in -80isize..=80 {
                let base = 100usize;
                let mut buf = pattern(n + 2 * base);
                let mut want = buf.clone();
                let to = base.checked_add_signed(shift).expect("in range");
                want.copy_within(base..base + n, to);
                // SAFETY: source and destination lie within `buf` (`base` > 80).
                unsafe {
                    let p = buf.as_mut_ptr();
                    copy_overlapping(p.add(to), p.add(base), n);
                }
                assert_eq!(buf, want, "n {n} shift {shift}");
            }
        }
    }

    /// Apart ranges through `copy_overlapping` too, and a large copy (rep's own word count).
    #[test]
    fn moves_apart_ranges_and_large_ones() {
        let src = pattern(1 << 20);
        let mut dst = vec![0u8; (1 << 20) + 3];
        // SAFETY: `dst` holds `src`'s length after offset 3.
        unsafe { copy_overlapping(dst.as_mut_ptr().add(3), src.as_ptr(), src.len()) };
        assert_eq!(&dst[3..], &src[..]);
        // SAFETY: the same, through `copy`.
        unsafe { copy(dst.as_mut_ptr(), src.as_ptr().add(5), src.len() - 5) };
        assert_eq!(&dst[..src.len() - 5], &src[5..]);
    }
}
