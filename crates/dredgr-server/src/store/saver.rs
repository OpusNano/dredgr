//! Writes from the request path to the store without anyone waiting: indexers' sessions (D-161)
//! and their back-off and status (D-169).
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
use super::status;
use crate::indexer::Backoff;

#[derive(Default)]
struct Pending {
    sessions: HashMap<u32, ([u8; 32], Cookies)>,
    statuses: HashMap<u32, Backoff>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.statuses.is_empty()
    }
}

pub struct Saver {
    store: Store,
    pending: Mutex<Pending>,
    /// A write job is queued and has not yet taken `pending`.
    queued: AtomicBool,
}

impl Saver {
    pub fn new(store: Store) -> Arc<Saver> {
        Arc::new(Saver { store, pending: Mutex::new(Pending::default()), queued: AtomicBool::new(false) })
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
        let batch = std::mem::take(&mut *self.pending());
        let now = crate::indexer::unix_now();
        // Not retried: the next change saves it again; until then a restart starts from the
        // copy saved before.
        if !batch.sessions.is_empty() {
            let sessions: Vec<(u32, [u8; 32], Cookies)> = batch.sessions.into_iter().map(|(id, (c, k))| (id, c, k)).collect();
            if let Err(e) = sessions::write(conn, &sessions, now) {
                eprintln!("dredgr: saving {} session(s): {e}", sessions.len());
            }
        }
        if !batch.statuses.is_empty() {
            let statuses: Vec<(u32, Backoff)> = batch.statuses.into_iter().collect();
            if let Err(e) = status::write(conn, &statuses) {
                eprintln!("dredgr: saving {} indexer status(es): {e}", statuses.len());
            }
        }
    }
}
