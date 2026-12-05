//! Waits for a host's turn that end on time.
//!
//! tokio's timer counts in 1 ms ticks: a wait ends at the first tick after its instant and the
//! runtime parks for whole milliseconds, so a spaced request went out ~1.1 ms late (p50; two of the
//! 2.9 ms a grab through a download block took beyond the site's time). On Linux the wait also arms
//! a `timerfd` (a high-resolution timer the kernel never fires early) registered with the runtime's
//! I/O driver, which wakes it as soon as the instant comes; whichever of the two ends first ends
//! the wait. tokio's own sleep stays in the race, so the wait never ends later than before, works
//! where no `timerfd` could be made, on other systems, and on a paused test clock (the `timerfd`
//! runs on real time and loses there). The spacing is unchanged: neither ends before the instant.

use tokio::time::Instant;

/// Sleep until `at`, waking within microseconds of it rather than at tokio's next tick.
pub async fn sleep_until(at: Instant) {
    let now = Instant::now();
    if at <= now {
        return;
    }
    let tick = tokio::time::sleep_until(at);
    #[cfg(target_os = "linux")]
    if let Some(fd) = linux::Timer::after(at - now) {
        tokio::pin!(tick);
        tokio::select! {
            biased;
            // Never before the instant, whatever the two clocks say (they are the same one,
            // `CLOCK_MONOTONIC`, outside a paused test clock).
            () = fd.fired() => if Instant::now() < at { tick.await },
            () = &mut tick => {}
        }
        return;
    }
    tick.await;
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::time::Duration;
    use tokio::io::unix::AsyncFd;
    use tokio::io::Interest;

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// On a real clock the wait ends on time: never before the instant, and on Linux (the
    /// `timerfd`) well before tokio's next tick would have ended it (the median of 20 waits under
    /// 0.3 ms late). Elsewhere tokio's tick ends it: 1.2 ms late under Wine; a
    /// Windows timer of its own waits for a Windows machine to measure it on (issue #11).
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
        #[cfg(target_os = "linux")]
        assert!(late[10] < Duration::from_micros(300), "median {:?} late", late[10]);
    }

    /// A paused test clock still ends the wait exactly at the instant (tokio's timer wins).
    #[tokio::test(start_paused = true)]
    async fn a_paused_clock_ends_it_at_the_instant() {
        let t0 = Instant::now();
        sleep_until(t0 + Duration::from_secs(2)).await;
        assert_eq!(t0.elapsed(), Duration::from_secs(2));
        sleep_until(t0).await;
        assert_eq!(t0.elapsed(), Duration::from_secs(2), "an instant already past ends at once");
    }
}
