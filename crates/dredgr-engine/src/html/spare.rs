//! Buffers kept per thread for the next parse, which any thread can free (D-322).
//!
//! Each thread reuses the set it last gave back, so a parse writes into memory that is mapped and
//! still in that core's cache (a set shared by all threads was measured slower under bursts:
//! D1 +4.5 to 6.6%, D-322). A thread's slot is also listed in its [`Spares`], so that
//! [`Spares::release`] can empty every thread's slot from one thread (a plain thread-local slot
//! can be emptied only by its own thread).

use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// One thread's kept value.
pub(crate) type Slot<T> = Arc<Mutex<Option<T>>>;

/// Every live thread's slot for one kind of spare.
pub(crate) struct Spares<T> {
    slots: Mutex<Vec<Weak<Mutex<Option<T>>>>>,
}

/// A lock that a panic while holding it leaves usable (a slot is only taken or set).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T> Spares<T> {
    pub(crate) const fn new() -> Spares<T> {
        Spares { slots: Mutex::new(Vec::new()) }
    }

    /// A new thread's slot, listed here (slots of ended threads dropped from the list).
    pub(crate) fn register(&self) -> Slot<T> {
        let slot = Arc::new(Mutex::new(None));
        let mut slots = lock(&self.slots);
        slots.retain(|s| s.strong_count() > 0);
        slots.push(Arc::downgrade(&slot));
        slot
    }

    /// Frees what every thread's slot keeps.
    pub(crate) fn release(&self) {
        for slot in lock(&self.slots).iter().filter_map(Weak::upgrade) {
            let kept = lock(&slot).take();
            drop(kept);
        }
    }

    /// The sum of `size` over what the slots keep.
    pub(crate) fn sum(&self, size: impl Fn(&T) -> usize) -> usize {
        lock(&self.slots).iter().filter_map(Weak::upgrade).map(|s| lock(&s).as_ref().map_or(0, &size)).sum()
    }
}

/// Takes what a thread's slot keeps (nothing on a thread that is shutting down).
pub(crate) fn take<T>(slot: &'static std::thread::LocalKey<Slot<T>>) -> Option<T> {
    slot.try_with(|s| lock(s).take()).ok().flatten()
}

/// Keeps `value` in this thread's slot, freeing what it held (just frees it on a thread that is
/// shutting down).
pub(crate) fn keep<T>(slot: &'static std::thread::LocalKey<Slot<T>>, value: T) {
    let old = slot.try_with(|s| lock(s).replace(value));
    drop(old);
}
