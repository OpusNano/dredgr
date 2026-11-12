//! glibc malloc settings for this server's allocation pattern (D-077).
//!
//! Every search allocates and frees a few large buffers: the site's answer (up to a few hundred
//! kB), the release list, the feed it writes (about 150 kB for 100 items). With glibc's defaults
//! those are mapped and unmapped per search, or the heap top is grown and trimmed back, and each
//! time the kernel hands out fresh zeroed pages again (page faults). Keeping large blocks on the
//! heap and the freed heap top mapped makes the next search reuse them.

/// Apply the settings; call once at start, before other threads allocate.
pub fn tune() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `mallopt` only changes allocator parameters; called before other threads start.
    unsafe {
        // Blocks below this come from the heap rather than their own mapping (default: 128 kB,
        // rising with use).
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
        // Freed space at the heap top is returned to the kernel only above this (default: 128
        // kB, rising with use).
        libc::mallopt(libc::M_TRIM_THRESHOLD, TRIM_THRESHOLD);
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MMAP_THRESHOLD: libc::c_int = 4 << 20;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const TRIM_THRESHOLD: libc::c_int = 32 << 20;
