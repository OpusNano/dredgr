//! What a site's pages showed, kept between searches of one indexer: for sites whose lists show
//! too little, so that every kept row costs one more page (DonTorrent, MejorTorrent, 1TamilMV). A
//! page read once is read again only when its time is up or its row reads differently in the
//! list; an RSS sync then asks only the rows new since the last one.
//!
//! Only pages read as wanted are kept: a page gone or failing is asked again next time. The
//! store is the indexer's own (it goes when the indexer is changed or removed) and holds at
//! most [`MAX`] pages, the oldest dropped first.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use dredgr_engine::date::Timestamp;

/// The pages one indexer keeps at most: a site's whole newest list many times over, a few
/// hundred bytes each as read.
pub(crate) const MAX: usize = 2000;

struct Entry<T> {
    /// The row as the list showed it when its page was read.
    row: String,
    read: Timestamp,
    until: Timestamp,
    page: Arc<T>,
}

impl<T> Entry<T> {
    /// Fresh from when it was read until its time is up: a clock set back (the host's set again)
    /// leaves nothing fresh rather than all of it.
    fn fresh_at(&self, now: Timestamp) -> bool {
        self.read <= now && now < self.until
    }
}

/// Pages read, by address.
pub(crate) struct Kept<T> {
    pages: Mutex<HashMap<String, Entry<T>>>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept { pages: Mutex::new(HashMap::new()) }
    }
}

impl<T> fmt::Debug for Kept<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Kept({} pages)", self.pages.lock().unwrap_or_else(PoisonError::into_inner).len())
    }
}

impl<T> Kept<T> {
    /// The page at `address`, still fresh at `now`, read for a row the list showed as `row`.
    pub(crate) fn get(&self, address: &str, row: &str, now: Timestamp) -> Option<Arc<T>> {
        let pages = self.pages.lock().unwrap_or_else(PoisonError::into_inner);
        pages.get(address).filter(|e| e.row == row && e.fresh_at(now)).map(|e| Arc::clone(&e.page))
    }

    /// Keep `page`, read at `now` for `row`, for `life` seconds.
    pub(crate) fn put(&self, address: String, row: String, now: Timestamp, life: i64, page: Arc<T>) {
        let mut pages = self.pages.lock().unwrap_or_else(PoisonError::into_inner);
        if pages.len() >= MAX && !pages.contains_key(&address) {
            pages.retain(|_, e| e.fresh_at(now));
            if pages.len() >= MAX {
                let oldest = pages.iter().min_by_key(|(_, e)| e.read).map(|(a, _)| a.clone());
                if let Some(a) = oldest {
                    pages.remove(&a);
                }
            }
        }
        pages.insert(address, Entry { row, read: now, until: Timestamp(now.0.saturating_add(life)), page });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_for_the_same_row_only() {
        let kept = Kept::default();
        kept.put("a".into(), "Title (HD)".into(), Timestamp(100), 60, Arc::new(1));
        assert_eq!(kept.get("a", "Title (HD)", Timestamp(100)).as_deref(), Some(&1));
        assert_eq!(kept.get("a", "Title (HD)", Timestamp(159)).as_deref(), Some(&1));
        assert_eq!(kept.get("a", "Title (HD)", Timestamp(160)), None, "its time is up");
        assert_eq!(kept.get("a", "Title (4K)", Timestamp(120)), None, "the list shows the row differently");
        assert_eq!(kept.get("b", "Title (HD)", Timestamp(120)), None);
        assert_eq!(kept.get("a", "Title (HD)", Timestamp(99)), None, "a clock gone back");
    }

    #[test]
    fn bounded_dropping_the_stale_then_the_oldest() {
        let kept = Kept::default();
        for i in 0..MAX {
            kept.put(
                format!("p{i}"),
                String::new(),
                Timestamp(i as i64),
                if i == 5 { 1 } else { 1_000_000 },
                Arc::new(i),
            );
        }
        kept.put("new".into(), String::new(), Timestamp(MAX as i64), 1_000_000, Arc::new(0));
        assert_eq!(kept.get("p5", "", Timestamp(MAX as i64)), None, "the stale one went");
        assert!(kept.get("p0", "", Timestamp(MAX as i64)).is_some(), "the oldest stays while a stale one could go");
        kept.put("newer".into(), String::new(), Timestamp(MAX as i64), 1_000_000, Arc::new(0));
        assert_eq!(kept.get("p0", "", Timestamp(MAX as i64)), None, "then the oldest goes");
        assert!(
            kept.get("new", "", Timestamp(MAX as i64)).is_some()
                && kept.get("newer", "", Timestamp(MAX as i64)).is_some()
        );
        assert_eq!(kept.pages.lock().unwrap().len(), MAX);
    }
}
