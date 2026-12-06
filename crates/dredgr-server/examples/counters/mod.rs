//! Hardware counters of the calling thread around one piece of work, read through
//! `perf_event_open` as a group so all of them cover the same instructions. User space only
//! (`perf_event_paranoid` 2 allows that). The events are AMD Zen 5's (`perf list --details`).

/// The leading part of `struct perf_event_attr` (`PERF_ATTR_SIZE_VER8`, 136 bytes).
#[repr(C)]
struct Attr {
    kind: u32,
    size: u32,
    config: u64,
    sample_period: u64,
    sample_type: u64,
    read_format: u64,
    flags: u64,
    rest: [u64; 11],
}

const PERF_TYPE_SOFTWARE: u32 = 1;
const PERF_TYPE_RAW: u32 = 4;
/// Marks a software event (the kernel's own counts) in `SETS`.
const SW: u64 = 1 << 63;
const FORMAT_TOTAL_TIME_ENABLED: u64 = 1;
const FORMAT_TOTAL_TIME_RUNNING: u64 = 2;
const FORMAT_GROUP: u64 = 8;
const FLAG_DISABLED: u64 = 1;
const FLAG_EXCLUDE_KERNEL: u64 = 1 << 5;
const FLAG_EXCLUDE_HV: u64 = 1 << 6;
const IOC_ENABLE: libc::Ioctl = 0x2400;
const IOC_DISABLE: libc::Ioctl = 0x2401;
const IOC_RESET: libc::Ioctl = 0x2403;
const IOC_FLAG_GROUP: libc::c_ulong = 1;

/// An AMD core event as `perf list` writes it (`event=0x18e,umask=0x18`) in raw form.
pub const fn amd(event: u64, umask: u64) -> u64 {
    (event & 0xff) | (umask << 8) | ((event >> 8) << 32)
}

/// Zen 5 events: where each line came from, TLB walks, predictors.
pub const SETS: [&[(&str, u64)]; 3] = [
    &[
        ("cycles", amd(0x76, 0)),
        ("instructions", amd(0xc0, 0)),
        ("code lines from beyond L2", amd(0x83, 0)),
        ("code requests missing L2", amd(0x64, 0x01)),
        ("data demand lines from L3", amd(0x43, 0x02)),
        ("data demand lines from DRAM", amd(0x43, 0x48)),
    ],
    &[
        ("cycles", amd(0x76, 0)),
        ("L2 fills from DRAM, all", amd(0x165, 0x48)),
        ("code TLB walks", amd(0x85, 0x0f)),
        ("data TLB walks", amd(0x45, 0xf0)),
        ("branches mispredicted", amd(0xc3, 0)),
        ("op cache misses", amd(0x28f, 0x04)),
    ],
    &[
        ("cycles", amd(0x76, 0)),
        ("task clock, ns", SW | 1),
        ("page faults", SW | 2),
        ("context switches", SW | 3),
        ("CPU migrations", SW | 4),
    ],
];

pub struct Group {
    fds: Vec<i32>,
}

impl Group {
    pub fn open(events: &[(&str, u64)]) -> Result<Group, String> {
        let mut fds: Vec<i32> = Vec::new();
        for &(name, config) in events {
            let attr = Attr {
                kind: if config & SW != 0 { PERF_TYPE_SOFTWARE } else { PERF_TYPE_RAW },
                size: std::mem::size_of::<Attr>() as u32,
                config: config & !SW,
                sample_period: 0,
                sample_type: 0,
                read_format: FORMAT_GROUP | FORMAT_TOTAL_TIME_ENABLED | FORMAT_TOTAL_TIME_RUNNING,
                flags: FLAG_EXCLUDE_KERNEL | FLAG_EXCLUDE_HV | if fds.is_empty() { FLAG_DISABLED } else { 0 },
                rest: [0; 11],
            };
            let leader = fds.first().copied().unwrap_or(-1);
            // SAFETY: `attr` is a valid, fully initialised perf_event_attr of the size it states.
            let fd = unsafe { libc::syscall(libc::SYS_perf_event_open, &attr as *const Attr, 0, -1, leader, 0) } as i32;
            if fd < 0 {
                for fd in fds {
                    // SAFETY: closing descriptors this function opened.
                    unsafe { libc::close(fd) };
                }
                return Err(format!("{name}: {}", std::io::Error::last_os_error()));
            }
            fds.push(fd);
        }
        Ok(Group { fds })
    }

    pub fn start(&self) {
        // SAFETY: ioctls on the group leader this value owns.
        unsafe {
            libc::ioctl(self.fds[0], IOC_RESET, IOC_FLAG_GROUP);
            libc::ioctl(self.fds[0], IOC_ENABLE, IOC_FLAG_GROUP);
        }
    }

    /// The counts since `start`, or `None` if the group was not on the PMU the whole time.
    #[allow(dead_code, reason = "each example that shares this module uses one of the two")]
    pub fn stop(&self) -> Option<Vec<u64>> {
        let mut buf = vec![0u64; 3 + self.fds.len()];
        // SAFETY: ioctl and read on the leader into a buffer of the group's read size.
        let n = unsafe {
            libc::ioctl(self.fds[0], IOC_DISABLE, IOC_FLAG_GROUP);
            libc::read(self.fds[0], buf.as_mut_ptr().cast(), buf.len() * 8)
        };
        (n as usize == buf.len() * 8 && buf[1] == buf[2] && buf[1] > 0).then(|| buf[3..].to_vec())
    }
}

impl Group {
    /// The counts since `start`, scaled up by enabled over running time when the group shared
    /// the PMU (long runs over many threads, `serve_profile`), with the share it ran; `None` if it
    /// never ran.
    #[allow(dead_code, reason = "each example that shares this module uses one of the two")]
    pub fn stop_scaled(&self) -> Option<(Vec<u64>, f64)> {
        let mut buf = vec![0u64; 3 + self.fds.len()];
        // SAFETY: as in `stop`.
        let n = unsafe {
            libc::ioctl(self.fds[0], IOC_DISABLE, IOC_FLAG_GROUP);
            libc::read(self.fds[0], buf.as_mut_ptr().cast(), buf.len() * 8)
        };
        (n as usize == buf.len() * 8 && buf[2] > 0).then(|| {
            let share = buf[2] as f64 / buf[1] as f64;
            (buf[3..].iter().map(|&v| (v as f64 / share) as u64).collect(), share)
        })
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        for &fd in &self.fds {
            // SAFETY: closing descriptors this value owns.
            unsafe { libc::close(fd) };
        }
    }
}
