//! What changed, for those watching (`GET /dredgr/v1/events`, D-373): a client (the GUI) reads
//! a list again when it changed, instead of every 30 s.
//!
//! A change calls [`Hub::changed`] with the lists it touches: one relaxed add per list and, only
//! while a stream watches, a wake-up; nothing is built for a change nobody watches. Each stream
//! keeps the generation of every list as it last named it ([`Watch`]), so it can never miss a
//! change, only fold several into one (`crate::native::events` names them at most once a second).
//! Events with data of their own (a sync's report) go through a bounded broadcast; one that
//! falls behind is told so and reads what it shows again. The log's lines come from the log
//! itself (`crate::log::tail`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};

use bytes::Bytes;

crate::openapi::api_enum! {
    /// A list of the API's that changed: read it again.
    pub enum List {
        /// `GET /indexers`: one was made, changed or removed, or its status changed (a failure,
        /// a back-off, a site answering again).
        Indexers = "indexers",
        /// `GET /apps`: one was made, changed or removed, synced or tested.
        Apps = "apps",
        /// `GET /syncprofiles`.
        SyncProfiles = "syncProfiles",
        /// `GET /proxies`.
        Proxies = "proxies",
        /// `GET /tags`.
        Tags = "tags",
        /// `GET /webhooks`: one was made, changed or removed, or sent an event.
        Webhooks = "webhooks",
        /// `GET /settings`.
        Settings = "settings",
        /// `GET /health/checks`: what the checks find may have changed (looked at again every
        /// 15 s while a stream watches, as some issues come with time alone).
        Health = "health",
        /// `GET /history` and `GET /stats`: a query or a grab was recorded.
        History = "history",
        /// `GET /backups` and `GET /backups/schedule`: a backup was made or removed, or the
        /// schedule's hourly check ran (V12-f, D-405).
        Backups = "backups",
    }
}

impl List {
    pub const ALL: [List; 10] = [List::Indexers, List::Apps, List::SyncProfiles, List::Proxies, List::Tags, List::Webhooks, List::Settings, List::Health, List::History, List::Backups];

    fn bit(self) -> u32 {
        1 << self as u32
    }

    /// The lists named in `bits` ([`Watch::moved`]), in [`List::ALL`]'s order.
    pub fn of(bits: u32) -> Vec<List> {
        List::ALL.into_iter().filter(|l| bits & l.bit() != 0).collect()
    }
}

/// Events with data waiting for a stream that has not sent them yet; one further behind is
/// told it missed some.
const WAITING: usize = 64;

/// Where changes are announced; one per process (the store's [`crate::store::Saver`] holds it).
/// Cloned, it is the same hub.
#[derive(Clone)]
pub struct Hub(Arc<Inner>);

struct Inner {
    generations: [AtomicU64; List::ALL.len()],
    /// When each list last changed (unix ms), or the hub began ([`Hub::ages`]).
    changed_at: [AtomicI64; List::ALL.len()],
    watching: AtomicUsize,
    wake: tokio::sync::Notify,
    closed: AtomicBool,
    events: tokio::sync::broadcast::Sender<Bytes>,
}

impl Default for Hub {
    fn default() -> Hub {
        let now = now_ms();
        Hub(Arc::new(Inner {
            generations: Default::default(),
            changed_at: std::array::from_fn(|_| AtomicI64::new(now)),
            watching: AtomicUsize::new(0),
            wake: tokio::sync::Notify::new(),
            closed: AtomicBool::new(false),
            events: tokio::sync::broadcast::channel(WAITING).0,
        }))
    }
}

impl Hub {
    /// `lists` changed (call after the change is in place: a client reads it at once).
    pub fn changed(&self, lists: &[List]) {
        let now = now_ms();
        for l in lists {
            self.0.changed_at[*l as usize].fetch_max(now, Ordering::Relaxed);
            self.0.generations[*l as usize].fetch_add(1, Ordering::Release);
        }
        if self.watched() {
            self.0.wake.notify_waiters();
        }
    }

    /// Hand an event with data (framed whole: `event:`, `data:`, the blank line) to every stream;
    /// built by the caller only when [`Hub::watched`].
    pub fn send(&self, event: Bytes) {
        let _ = self.0.events.send(event);
    }

    /// How long ago (ms) each list last changed, or the hub (the process) began when it has not
    /// since: a client that read a list longer ago than that reads it again.
    pub fn ages(&self) -> [(List, u64); List::ALL.len()] {
        let now = now_ms();
        std::array::from_fn(|i| (List::ALL[i], now.saturating_sub(self.0.changed_at[i].load(Ordering::Relaxed)).max(0) as u64))
    }

    /// Whether a stream watches now.
    pub fn watched(&self) -> bool {
        self.0.watching.load(Ordering::Relaxed) > 0
    }

    /// End every stream (the process starts again, D-279: its clients reconnect to the new one).
    pub fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.wake.notify_waiters();
    }

    pub fn closed(&self) -> bool {
        self.0.closed.load(Ordering::Acquire)
    }

    /// A wake-up for the next change or the close: take it (and `enable` it) before looking
    /// ([`Watch::moved`]) and await it after, so a change in between is not slept through.
    pub fn woken(&self) -> tokio::sync::futures::Notified<'_> {
        self.0.wake.notified()
    }

    /// Watch from now on.
    pub fn watch(&self) -> Watch {
        let events = self.0.events.subscribe();
        self.0.watching.fetch_add(1, Ordering::Relaxed);
        let seen = std::array::from_fn(|i| self.0.generations[i].load(Ordering::Acquire));
        Watch { hub: self.clone(), seen, events }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// One stream's view of the [`Hub`].
pub struct Watch {
    hub: Hub,
    seen: [u64; List::ALL.len()],
    events: tokio::sync::broadcast::Receiver<Bytes>,
}

impl Watch {
    /// The lists that changed since the last call (or since [`Hub::watch`]), as [`List`] bits.
    pub fn moved(&mut self) -> u32 {
        let mut bits = 0;
        for (i, seen) in self.seen.iter_mut().enumerate() {
            let now = self.hub.0.generations[i].load(Ordering::Acquire);
            if now != *seen {
                *seen = now;
                bits |= List::ALL[i].bit();
            }
        }
        bits
    }

    /// The hub watched (its wake-up borrowed apart from this).
    pub fn hub(&self) -> Hub {
        self.hub.clone()
    }

    /// The next event with data; `Err(n)`: `n` were missed.
    pub async fn event(&mut self) -> Result<Bytes, u64> {
        loop {
            match self.events.recv().await {
                Ok(b) => return Ok(b),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => return Err(n),
                // The sender lives in the hub this holds: never closed.
                Err(tokio::sync::broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.hub.0.watching.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_sees_each_list_that_moved_once() {
        let hub = Hub::default();
        hub.changed(&[List::History]);
        let mut w = hub.watch();
        assert_eq!(w.moved(), 0, "what changed before it watched is not news");
        hub.changed(&[List::Indexers, List::Health]);
        hub.changed(&[List::Indexers]);
        assert_eq!(List::of(w.moved()), [List::Indexers, List::Health]);
        let ages = hub.ages();
        assert!(ages.iter().all(|(_, ms)| *ms < 60_000), "{ages:?}");
        assert_eq!(w.moved(), 0);
        assert!(hub.watched());
        drop(w);
        assert!(!hub.watched());
    }

    #[tokio::test]
    async fn a_change_between_the_look_and_the_wait_wakes() {
        let hub = Hub::default();
        let mut w = hub.watch();
        let woken = hub.woken();
        tokio::pin!(woken);
        woken.as_mut().enable();
        assert_eq!(w.moved(), 0);
        hub.changed(&[List::Tags]);
        tokio::time::timeout(std::time::Duration::from_secs(1), woken).await.expect("woken");
        assert_eq!(List::of(w.moved()), [List::Tags]);
    }
}
