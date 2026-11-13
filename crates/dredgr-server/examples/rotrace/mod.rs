//! Every read of the program's read-only data during one piece of work, with the instruction
//! that made it (D-096): the tables, constants, vtables and GOT entries a cold search fetches
//! (D-095 put them at about 160 cycles a line). The executable's read-only mappings (`.rodata`
//! and its neighbours, and the RELRO part: `.data.rel.ro`, the GOT) are made unreadable; each
//! read faults, the handler records the address and the instruction, opens that page and sets
//! the trap flag; after that one instruction the trap handler closes the page again. So every
//! read is seen, not just the first of a page.
//!
//! The handlers read no read-only data themselves: no library calls (the `mprotect` system call
//! is made directly, since a call through the PLT reads the GOT), no tables, no formatting. Only
//! the calling thread may run while tracing.

use std::arch::asm;

const MAX: usize = 1 << 21;
const PROT_NONE: u64 = 0;
const PROT_READ: u64 = 1;
const TRAP_FLAG: i64 = 0x100;

static mut LOG: [(u64, u64); MAX] = [(0, 0); MAX];
static mut N: usize = 0;
/// Pages opened for the instruction being stepped (one instruction can read two).
static mut OPEN: [u64; 8] = [0; 8];
static mut NOPEN: usize = 0;
static mut RANGES: [(u64, u64); 16] = [(0, 0); 16];
static mut NRANGES: usize = 0;

/// The `mprotect` system call, without libc.
unsafe fn sys_mprotect(addr: u64, len: u64, prot: u64) -> i64 {
    let ret: i64;
    // SAFETY: the caller passes a page-aligned range of this process's own mappings.
    unsafe {
        asm!("syscall", inlateout("rax") 10i64 => ret, in("rdi") addr, in("rsi") len, in("rdx") prot,
             lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    ret
}

/// Ends the process at once, without libc (a fault outside the traced ranges).
unsafe fn sys_exit(code: i64) -> ! {
    // SAFETY: `exit_group` does not return.
    unsafe { asm!("syscall", in("rax") 231i64, in("rdi") code, options(noreturn, nostack)) }
}

extern "C" fn on_segv(_sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    // SAFETY: the kernel passes a valid siginfo and ucontext; only this thread runs.
    unsafe {
        let addr = (*info).si_addr() as u64;
        let uc = ctx as *mut libc::ucontext_t;
        let ip = (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as u64;
        let mut inside = false;
        let mut i = 0;
        while i < NRANGES {
            if RANGES[i].0 <= addr && addr < RANGES[i].1 {
                inside = true;
            }
            i += 1;
        }
        if !inside || NOPEN == 8 {
            sys_exit(97);
        }
        if N < MAX {
            LOG[N] = (addr, ip);
            N += 1;
        }
        let page = addr & !4095;
        sys_mprotect(page, 4096, PROT_READ);
        OPEN[NOPEN] = page;
        NOPEN += 1;
        (*uc).uc_mcontext.gregs[libc::REG_EFL as usize] |= TRAP_FLAG;
    }
}

extern "C" fn on_trap(_sig: libc::c_int, _info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    // SAFETY: as in `on_segv`.
    unsafe {
        let mut i = 0;
        while i < NOPEN {
            sys_mprotect(OPEN[i], 4096, PROT_NONE);
            i += 1;
        }
        NOPEN = 0;
        let uc = ctx as *mut libc::ucontext_t;
        (*uc).uc_mcontext.gregs[libc::REG_EFL as usize] &= !TRAP_FLAG;
    }
}

/// Runs `f` with the executable's read-only data traced. Returns the load base of the
/// executable and every read as (data address, instruction address), both relative to that
/// base (as `nm` prints them).
pub fn trace(f: impl FnOnce()) -> (u64, Vec<(u64, u64)>) {
    let exe = std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let maps = std::fs::read_to_string("/proc/self/maps").expect("maps");
    let mut base = u64::MAX;
    let mut ranges = Vec::new();
    for line in maps.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.get(5) != Some(&exe.as_str()) {
            continue;
        }
        let Some((a, b)) = f[0].split_once('-') else { continue };
        let (a, b) = (u64::from_str_radix(a, 16).expect("maps"), u64::from_str_radix(b, 16).expect("maps"));
        let off = u64::from_str_radix(f[2], 16).expect("maps");
        base = base.min(a - off);
        if f[1] == "r--p" {
            ranges.push((a, b));
        }
    }
    assert!(!ranges.is_empty() && ranges.len() <= 16, "read-only mappings of {exe}: {ranges:?}");
    // SAFETY: installing handlers and protecting our own mappings; the statics are touched only
    // by this thread and its signal handlers.
    unsafe {
        for (i, r) in ranges.iter().enumerate() {
            RANGES[i] = *r;
        }
        NRANGES = ranges.len();
        N = 0;
        for (sig, handler) in [(libc::SIGSEGV, on_segv as *const () as usize), (libc::SIGTRAP, on_trap as *const () as usize)] {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = handler;
            sa.sa_flags = libc::SA_SIGINFO;
            libc::sigemptyset(&mut sa.sa_mask);
            assert_eq!(libc::sigaction(sig, &sa, std::ptr::null_mut()), 0);
        }
        for &(a, b) in &ranges {
            assert_eq!(sys_mprotect(a, b - a, PROT_NONE), 0);
        }
    }
    f();
    // SAFETY: as above; the work is done, so nothing reads the mappings until they are open.
    let log = unsafe {
        for &(a, b) in &ranges {
            sys_mprotect(a, b - a, PROT_READ);
        }
        for sig in [libc::SIGSEGV, libc::SIGTRAP] {
            libc::signal(sig, libc::SIG_DFL);
        }
        let n = N;
        let log = &*std::ptr::addr_of!(LOG);
        log[..n].iter().map(|&(a, ip)| (a - base, ip - base)).collect()
    };
    (base, log)
}
