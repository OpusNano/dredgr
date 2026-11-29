//! Failed logins slowed per client (V11-b3 step 3, D-384). [`FREE`] failures cost nothing; each
//! further one blocks the client 2^(n-3) seconds, at most [`LONGEST_MS`]. A blocked client is
//! answered at once (429 with `Retry-After`) and no hash is computed. A good login clears the
//! count, [`QUIET_MS`] without a failure forgets it, and at most [`MOST`] clients are held, the
//! one that failed longest ago pushed out.
//!
//! A client has one check at a time: another sent while one runs waits as a blocked one
//! does, so a burst of logins sent at once cannot all pass before the first failure counts.
//! The client is `auth::local::client` (`None`, an unknown peer, is one client).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

/// Failures that cost nothing.
pub const FREE: u32 = 3;
/// The longest block: 5 minutes.
pub const LONGEST_MS: i64 = 300_000;
/// How long without a failure forgets a client's: 15 minutes.
pub const QUIET_MS: i64 = 900_000;
/// The most clients held.
pub const MOST: usize = 10_000;

struct Held {
    failures: u32,
    /// Unix ms of the last failure (or of the first attempt, while none failed).
    last_ms: i64,
    /// Blocked until then (Unix ms).
    until_ms: i64,
    /// A check of this client's runs.
    busy: bool,
}

/// The failed logins per client.
#[derive(Default)]
pub struct Failures {
    held: Mutex<HashMap<Option<IpAddr>, Held>>,
}

impl std::fmt::Debug for Failures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Failures").field("held", &self.len()).finish()
    }
}

/// How long the `n`th failure blocks, in ms: none for the first [`FREE`], then 2^(n-3) s.
pub fn block_ms(n: u32) -> i64 {
    if n <= FREE { 0 } else { (1000i64 << (n - FREE).min(20)).min(LONGEST_MS) }
}

impl Failures {
    pub fn len(&self) -> usize {
        self.held.lock().expect("failures lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A check for `client` at `now_ms` may run: the attempt to resolve with its outcome. `Err`
    /// with the seconds to wait (at least 1) while the client is blocked or has a check running.
    pub fn begin(&self, client: Option<IpAddr>, now_ms: i64) -> Result<Attempt<'_>, u64> {
        let mut held = self.held.lock().expect("failures lock");
        if let Some(h) = held.get_mut(&client) {
            if h.busy {
                return Err(1);
            }
            if now_ms < h.until_ms {
                return Err(((h.until_ms - now_ms + 999) / 1000) as u64);
            }
            if now_ms - h.last_ms >= QUIET_MS {
                (h.failures, h.until_ms) = (0, 0);
            }
            h.busy = true;
        } else {
            if held.len() >= MOST {
                held.retain(|_, h| h.busy || (h.failures > 0 && now_ms - h.last_ms < QUIET_MS));
            }
            if held.len() >= MOST
                && let Some(oldest) = held.iter().filter(|(_, h)| !h.busy).min_by_key(|(_, h)| h.last_ms).map(|(k, _)| *k)
            {
                held.remove(&oldest);
            }
            held.insert(client, Held { failures: 0, last_ms: now_ms, until_ms: 0, busy: true });
        }
        Ok(Attempt { failures: self, client, done: false })
    }
}

/// A check that may run; resolved with [`Attempt::failed`] or [`Attempt::succeeded`]. Dropped
/// unresolved (the client went away mid-check), it counts as neither.
pub struct Attempt<'a> {
    failures: &'a Failures,
    client: Option<IpAddr>,
    done: bool,
}

impl Attempt<'_> {
    /// The check failed at `now_ms`: the client's failures so far, and the ms it is now blocked.
    pub fn failed(mut self, now_ms: i64) -> (u32, i64) {
        self.done = true;
        let mut held = self.failures.held.lock().expect("failures lock");
        let Some(h) = held.get_mut(&self.client) else { return (0, 0) };
        h.failures += 1;
        h.last_ms = now_ms;
        let block = block_ms(h.failures);
        h.until_ms = now_ms + block;
        h.busy = false;
        (h.failures, block)
    }

    /// The check succeeded: the client's count is cleared.
    pub fn succeeded(mut self) {
        self.done = true;
        self.failures.held.lock().expect("failures lock").remove(&self.client);
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut held = self.failures.held.lock().expect("failures lock");
        if let Some(h) = held.get_mut(&self.client) {
            h.busy = false;
            if h.failures == 0 {
                held.remove(&self.client);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u32) -> Option<IpAddr> {
        Some(IpAddr::V4(n.into()))
    }

    #[test]
    fn the_blocks_double_from_the_fourth_failure_to_five_minutes() {
        let got: Vec<i64> = (1..=12).map(block_ms).collect();
        assert_eq!(got, [0, 0, 0, 2_000, 4_000, 8_000, 16_000, 32_000, 64_000, 128_000, 256_000, 300_000]);
        assert_eq!(block_ms(u32::MAX), LONGEST_MS);
    }

    #[test]
    fn a_blocked_client_waits_and_a_good_login_or_quiet_clears_it() {
        let f = Failures::default();
        let t = 1_000_000_000_000;
        for n in 1..=3 {
            assert_eq!(f.begin(ip(1), t).expect("free").failed(t), (n, 0));
        }
        assert_eq!(f.begin(ip(1), t).expect("the fourth runs").failed(t), (4, 2_000));
        assert_eq!(f.begin(ip(1), t).err(), Some(2));
        assert_eq!(f.begin(ip(1), t + 1_001).err(), Some(1), "rounded up");
        assert!(f.begin(ip(2), t).is_ok(), "another client is not blocked");
        assert_eq!(f.begin(ip(1), t + 2_000).expect("its block is over").failed(t + 2_000), (5, 4_000));
        assert_eq!(f.begin(ip(1), t + 5_999).err(), Some(1));
        f.begin(ip(1), t + 6_000).expect("over").succeeded();
        assert_eq!(f.begin(ip(1), t + 6_000).expect("cleared").failed(t + 6_000), (1, 0));
        // Quiet: forgotten 15 minutes after its last failure, not a ms before.
        let f = Failures::default();
        for _ in 0..12 {
            let at = f.held.lock().expect("lock").get(&ip(1)).map_or(t, |h| h.until_ms);
            f.begin(ip(1), at).expect("in turn").failed(at);
        }
        let last = f.held.lock().expect("lock")[&ip(1)].last_ms;
        assert_eq!(f.begin(ip(1), last + LONGEST_MS - 1).err(), Some(1));
        assert_eq!(f.begin(ip(1), last + QUIET_MS - 1).expect("block over").failed(last + QUIET_MS - 1), (13, LONGEST_MS));
        let last = last + QUIET_MS - 1;
        assert_eq!(f.begin(ip(1), last + QUIET_MS).expect("quiet").failed(last + QUIET_MS), (1, 0));
    }

    #[test]
    fn one_check_at_a_time_per_client_and_a_dropped_one_counts_not() {
        let f = Failures::default();
        let a = f.begin(ip(1), 0).expect("first");
        assert_eq!(f.begin(ip(1), 0).err(), Some(1), "a second while one runs");
        drop(a);
        assert!(f.is_empty(), "dropped unresolved, no failure kept");
        f.begin(ip(1), 0).expect("again").failed(0);
        drop(f.begin(ip(1), 0).expect("again"));
        assert_eq!(f.held.lock().expect("lock")[&ip(1)].failures, 1);
        assert!(!f.held.lock().expect("lock")[&ip(1)].busy);
        assert!(f.begin(None, 0).is_ok(), "an unknown peer is one client");
    }

    #[test]
    fn at_most_ten_thousand_clients_the_longest_quiet_pushed_out() {
        let f = Failures::default();
        for n in 0..MOST as u32 {
            f.begin(ip(n), i64::from(n)).expect("free").failed(i64::from(n));
        }
        assert_eq!(f.len(), MOST);
        f.begin(ip(MOST as u32), 20_000).expect("free").failed(20_000);
        assert_eq!(f.len(), MOST);
        assert!(!f.held.lock().expect("lock").contains_key(&ip(0)), "the oldest went");
        assert!(f.held.lock().expect("lock").contains_key(&ip(1)));
        // Quiet ones go first, all at once.
        f.begin(ip(MOST as u32 + 1), QUIET_MS + 10_000).expect("free").failed(QUIET_MS + 10_000);
        assert_eq!(f.len(), 2, "every client quiet for 15 minutes forgotten");
    }
}
