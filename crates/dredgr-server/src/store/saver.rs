//! Writes from the request path to the store without anyone waiting: indexers' sessions (D-161),
//! their back-off and status (D-169), the uses counted against their limits (D-186), and the
//! history of queries and grabs (D-257).
//!
//! A search that changed either hands a copy to the [`Saver`] and goes on; the store's writer
//! thread writes the newest copy of each, many changes in one transaction when they come
//! together. One write job is queued at a time; changes that come meanwhile wait in `pending`
//! (the newest per indexer) and go with the next one.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Connection;

use super::Store;
use super::sessions::{self, Cookies};
use super::{history, status, uses};
use crate::indexer::Backoff;
use crate::limits::Use;

/// The most uses kept waiting for the store (a store that cannot write must not grow them
/// without end); past it the newest are not saved.
const MOST_USES: usize = 1 << 16;

/// History entries waiting before a write job is queued for them (else the idle sweep's job
/// takes them): a busy minute is written in a few transactions, not one per search.
const HISTORY_BATCH: usize = 256;

/// The most history entries kept waiting for the store; past it the newest are not saved (a
/// store that cannot write must not grow them without end). Far more than the writer falls
/// behind by: it writes a batch in a few milliseconds.
const MOST_HISTORY: usize = 1 << 14;

#[derive(Default)]
struct Pending {
    sessions: HashMap<u32, ([u8; 32], Cookies)>,
    statuses: HashMap<u32, Backoff>,
    /// Uses counted since the last write, in the order counted.
    uses: Vec<(u32, Use, i64)>,
    /// History entries since the last write, in the order they ended.
    history: history::Packed,
    /// Entries not kept because [`MOST_HISTORY`] were waiting, since the last write said so.
    history_dropped: usize,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.statuses.is_empty() && self.uses.is_empty() && self.history.is_empty()
    }

    /// Empty, every buffer kept for the next changes.
    fn clear(&mut self) {
        self.sessions.clear();
        self.statuses.clear();
        self.uses.clear();
        self.history.clear();
        self.history_dropped = 0;
    }
}

pub struct Saver {
    store: Store,
    pending: Mutex<Pending>,
    /// The buffers of the last batch written, emptied: swapped in for `pending`'s at the next
    /// write, so changes waiting reuse two sets of buffers and no new ones (D-319). Only the
    /// writer thread takes it.
    spare: Mutex<Pending>,
    /// A write job is queued and has not yet taken `pending`.
    queued: AtomicBool,
    /// The metrics endpoint's counters, fed by the history entries this saver writes (D-258).
    metrics: crate::metrics::Metrics,
    /// Where the changes saved here (and the process's others) are announced (D-373).
    events: crate::events::Hub,
}

impl Saver {
    pub fn new(store: Store) -> Arc<Saver> {
        Arc::new(Saver { store, pending: Mutex::new(Pending::default()), spare: Mutex::new(Pending::default()), queued: AtomicBool::new(false), metrics: Default::default(), events: Default::default() })
    }

    /// The counters of the history entries handed to the store so far (`crate::metrics`).
    pub fn metrics(&self) -> &crate::metrics::Metrics {
        &self.metrics
    }

    /// The process's announcements of what changed (`GET /events`).
    pub fn events(&self) -> &crate::events::Hub {
        &self.events
    }

    /// The history buffers the entries waiting now are packed into (a test of their reuse).
    #[cfg(test)]
    pub(crate) fn history_buffers(&self) -> ((*const history::Row, usize), (*const u8, usize)) {
        self.pending().history.buffers()
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Save an indexer's session (its cookies as they are now). Never waits for the store. Call
    /// in the order the session changed (under the indexer's session lock): the last call wins.
    pub fn save_session(self: &Arc<Self>, id: u32, credentials: [u8; 32], cookies: Cookies) {
        self.pending().sessions.insert(id, (credentials, cookies));
        self.queue();
    }

    /// Save an indexer's back-off and status as they are now. Never waits for the store. Call in
    /// the order they changed (under the indexer's back-off lock): the last call wins.
    pub fn save_status(self: &Arc<Self>, id: u32, backoff: Backoff) {
        self.pending().statuses.insert(id, backoff);
        self.queue();
        // `GET /indexers` reads the status from the indexer, not the store: there now.
        self.events.changed(&[crate::events::List::Indexers, crate::events::List::Health]);
    }

    /// Save a use counted against an indexer's limits. Never waits for the store, and queues no
    /// write of its own: it goes with the next job (the idle sweep's at the latest).
    pub fn save_use(&self, id: u32, kind: Use, at: i64) {
        let mut p = self.pending();
        if p.uses.len() < MOST_USES {
            p.uses.push((id, kind, at));
        }
    }

    /// Save a query's or grab's history entry. Never waits for the store; queues a write job
    /// once [`HISTORY_BATCH`] entries wait, else the entry goes with the next job.
    pub fn save_history(self: &Arc<Self>, entry: crate::history::Entry) {
        let waiting = {
            let mut p = self.pending();
            if p.history.len() < MOST_HISTORY {
                p.history.push(&entry);
            } else {
                p.history_dropped += 1;
            }
            p.history.len()
        };
        if waiting >= HISTORY_BATCH {
            self.queue();
        }
        // `GET /history` and `/stats` write what waits first.
        self.events.changed(&[crate::events::List::History]);
    }

    /// Queue a write job if none is queued and something is pending. Also called by the idle
    /// sweep: a job the full queue refused is queued there.
    pub fn queue(self: &Arc<Self>) {
        if self.pending().is_empty() || self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = Arc::clone(self);
        if !self.store.submit(move |conn| me.write_pending(conn)) {
            self.queued.store(false, Ordering::Release);
        }
    }

    /// Write what is pending and wait until it is written (at a clean stop, before the store
    /// closes).
    pub async fn flush(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = self
            .store
            .call(move |conn| {
                me.write_pending(conn);
                Ok(())
            })
            .await;
    }

    /// On the writer thread. The flag is cleared before `pending` is taken, so a save after the
    /// take queues a job of its own.
    fn write_pending(&self, conn: &mut Connection) {
        self.queued.store(false, Ordering::Release);
        let mut batch = std::mem::take(&mut *self.spare.lock().unwrap_or_else(PoisonError::into_inner));
        std::mem::swap(&mut batch, &mut *self.pending());
        let now = crate::indexer::unix_now();
        // Not retried: the next change saves it again; until then a restart starts from the
        // copy saved before.
        if !batch.sessions.is_empty() {
            let sessions: Vec<(u32, [u8; 32], Cookies)> = batch.sessions.drain().map(|(id, (c, k))| (id, c, k)).collect();
            if let Err(e) = sessions::write(conn, &sessions, now) {
                crate::log!(Error, "saving {} session(s): {e}", sessions.len());
            }
        }
        if !batch.statuses.is_empty() {
            let statuses: Vec<(u32, Backoff)> = batch.statuses.drain().collect();
            if let Err(e) = status::write(conn, &statuses) {
                crate::log!(Error, "saving {} indexer status(es): {e}", statuses.len());
            }
        }
        if !batch.uses.is_empty()
            && let Err(e) = uses::write(conn, &batch.uses, now)
        {
            crate::log!(Error, "saving {} indexer use(s): {e}", batch.uses.len());
        }
        // Counted whether or not the write below works: they happened.
        self.metrics.add(&batch.history);
        if batch.history_dropped > 0 {
            self.metrics.add_dropped(batch.history_dropped);
            crate::log!(Warn, "{} history entr(ies) not saved: the store fell behind", batch.history_dropped);
        }
        if !batch.history.is_empty()
            && let Err(e) = history::write(conn, &batch.history)
        {
            crate::log!(Error, "saving {} history entr(ies): {e}", batch.history.len());
        }
        batch.clear();
        *self.spare.lock().unwrap_or_else(PoisonError::into_inner) = batch;
    }
}
