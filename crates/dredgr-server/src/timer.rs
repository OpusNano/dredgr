//! Waits for a host's turn that end on time.
//!
//! tokio's timer counts in 1 ms ticks: a wait ends at the first tick after its instant and the
//! runtime parks for whole milliseconds, so a spaced request would go out about a millisecond
//! late; on Windows the park itself is rounded up to the system's timer tick, 15.6 ms by default.
//! So the wait also arms an operating system timer that wakes it as soon as the instant comes:
//! on Linux a `timerfd` (a high-resolution timer the kernel never fires early) registered with
//! the runtime's I/O driver; on Windows a waitable timer created with
//! `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (Windows 10 version 1803 and Server 2019 or newer)
//! whose signal the system's thread pool turns into a wake. Whichever of the two ends first ends
//! the wait. tokio's own sleep stays in the race, so the wait works where no such timer could be
//! made, on other systems, and on a paused test clock (the system timer runs on real time and
//! loses there). Neither ends before the instant.

use tokio::time::Instant;

/// Sleep until `at`, waking within microseconds of it rather than at tokio's next tick.
pub async fn sleep_until(at: Instant) {
    let now = Instant::now();
    if at <= now {
        return;
    }
    let tick = tokio::time::sleep_until(at);
    #[cfg(any(target_os = "linux", windows))]
    if let Some(timer) = os::Timer::after(at - now) {
        tokio::pin!(tick);
        tokio::select! {
            biased;
            // Never before the instant, whatever the two clocks say: on Linux they are the same
            // one, `CLOCK_MONOTONIC`, outside a paused test clock; on Windows the timer counts
            // interrupt time and tokio's clock the performance counter.
            () = timer.fired() => if Instant::now() < at { tick.await },
            () = &mut tick => {}
        }
        return;
    }
    tick.await;
}

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(windows)]
use windows as os;

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::time::Duration;
    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    /// A one-shot `timerfd` on `CLOCK_MONOTONIC`, readable once it has fired.
    pub struct Timer(AsyncFd<OwnedFd>);

    impl Timer {
        /// Armed to fire `after` from now; `None` if the system cannot make one (out of
        /// descriptors): the caller then waits on tokio's timer alone. Needs a runtime with I/O,
        /// as every request does.
        pub fn after(after: Duration) -> Option<Self> {
            // SAFETY: a plain system call with constant flags; the result is checked.
            let raw = unsafe { libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC) };
            if raw < 0 {
                return None;
            }
            // SAFETY: `raw` is a descriptor just opened and owned by nobody else.
            let fd = unsafe { OwnedFd::from_raw_fd(raw) };
            // A zero value disarms the timer: at least 1 ns.
            let after = after.max(Duration::from_nanos(1));
            let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // Below 10^9, so it fits `c_long` on every target (32-bit on ARMv7).
            let nanos = after.subsec_nanos() as libc::c_long;
            let spec = libc::itimerspec {
                it_interval: zero,
                it_value: libc::timespec { tv_sec: after.as_secs().try_into().ok()?, tv_nsec: nanos },
            };
            // SAFETY: `fd` is a timerfd; `spec` lives across the call; the old value is not asked.
            if unsafe { libc::timerfd_settime(fd.as_raw_fd(), 0, &spec, std::ptr::null_mut()) } != 0 {
                return None;
            }
            // SAFETY: the `OwnedFd` moves into the `AsyncFd`, which alone closes it, on drop.
            unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }.ok().map(Timer)
        }

        /// Ends when the timer has fired; never if the runtime is shutting down (the caller's
        /// tokio timer ends the wait then).
        pub async fn fired(&self) {
            if self.0.readable().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::ptr::null;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Notify;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, RegisterWaitForSingleObject,
        SetWaitableTimer, TIMER_ALL_ACCESS, UnregisterWaitEx, WT_EXECUTEINWAITTHREAD, WT_EXECUTEONLYONCE,
    };

    /// A one-shot high-resolution waitable timer and the thread-pool wait that signals `fired`
    /// when it expires. The fields end in this order: the wait is unregistered (blocking until a
    /// callback that is running has returned) before the timer is closed and `fired` released.
    pub struct Timer {
        _wait: Registration,
        _timer: OwnedHandle,
        fired: Arc<Notify>,
    }

    struct Registration(HANDLE);

    // SAFETY: a wait handle names a registration of the process's thread pool, which any thread
    // may unregister.
    unsafe impl Send for Registration {}
    // SAFETY: as above; the handle is only read to unregister it, on drop.
    unsafe impl Sync for Registration {}

    impl Drop for Registration {
        fn drop(&mut self) {
            // SAFETY: the handle came from `RegisterWaitForSingleObject` and is unregistered
            // once; `INVALID_HANDLE_VALUE` waits for a callback in progress, which only wakes a
            // task and never waits on this thread.
            unsafe { UnregisterWaitEx(self.0, INVALID_HANDLE_VALUE) };
        }
    }

    /// Runs on the thread-pool wait thread, once the timer has expired.
    unsafe extern "system" fn expired(context: *mut c_void, _timed_out: bool) {
        // SAFETY: `context` is the `Notify` the wait was registered with, which the `Timer`
        // keeps alive until the wait is unregistered.
        unsafe { &*context.cast::<Notify>() }.notify_one();
    }

    impl Timer {
        /// Armed to expire `after` from now; `None` if the system cannot make one (a Windows
        /// before the high-resolution flag, out of handles): the caller then waits on tokio's
        /// timer alone.
        pub fn after(after: Duration) -> Option<Self> {
            // SAFETY: plain system call with constant flags and no name or attributes; the result is checked.
            let raw = unsafe {
                CreateWaitableTimerExW(null(), null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
            };
            if raw.is_null() {
                return None;
            }
            // SAFETY: `raw` is a handle just created and owned by nobody else.
            let timer = unsafe { OwnedHandle::from_raw_handle(raw) };
            let fired = Arc::new(Notify::new());
            let mut wait: HANDLE = std::ptr::null_mut();
            // SAFETY: the timer handle is valid; `expired` only reads the `Notify`, which lives as long as the registration (see `Timer`).
            let registered = unsafe {
                RegisterWaitForSingleObject(
                    &mut wait,
                    raw,
                    Some(expired),
                    Arc::as_ptr(&fired).cast(),
                    INFINITE,
                    WT_EXECUTEONLYONCE | WT_EXECUTEINWAITTHREAD,
                )
            };
            if registered == 0 {
                return None;
            }
            let wait = Registration(wait);
            // Negative: relative to now, in units of 100 ns, rounded up so it never expires early.
            let due = -i64::try_from(after.as_nanos().div_ceil(100).max(1)).unwrap_or(i64::MAX);
            // SAFETY: `due` lives across the call; no period, completion routine or resume.
            if unsafe { SetWaitableTimer(raw, &due, 0, None, null(), 0) } == 0 {
                return None;
            }
            Some(Timer { _wait: wait, _timer: timer, fired })
        }

        /// Ends when the timer has expired.
        pub async fn fired(&self) {
            self.fired.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Where an operating system timer ends the wait (Linux, Windows) it is within a fraction of a
    /// millisecond; elsewhere tokio's tick does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wakes_on_time_never_early() {
        let mut late = Vec::new();
        for i in 0..20 {
            let at = Instant::now() + Duration::from_micros(1500 + 97 * i);
            sleep_until(at).await;
            let now = Instant::now();
            assert!(now >= at, "woke {:?} early", at - now);
            late.push(now - at);
        }
        late.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        println!(
            "lateness of {} waits: median {:.3} ms, worst {:.3} ms",
            late.len(),
            ms(late[late.len() / 2]),
            ms(late[late.len() - 1])
        );
        #[cfg(target_os = "linux")]
        assert!(late[10] < Duration::from_micros(300), "median {:?} late, as if on tokio's tick", late[10]);
        // On the system's 15.6 ms tick the median is past 12 ms; the bound leaves a busy runner room.
        #[cfg(windows)]
        assert!(late[10] < Duration::from_millis(4), "median {:?} late, as if on the system's tick", late[10]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_paused_clock_ends_it_at_the_instant() {
        let t0 = Instant::now();
        sleep_until(t0 + Duration::from_secs(2)).await;
        assert_eq!(t0.elapsed(), Duration::from_secs(2));
        sleep_until(t0).await;
        assert_eq!(t0.elapsed(), Duration::from_secs(2), "an instant already past ends at once");
    }
}
