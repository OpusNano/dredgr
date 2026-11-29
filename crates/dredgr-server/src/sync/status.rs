//! The apps' health, back-off and schedule (SY-c2, D-182), in memory: what dredgr knows of each
//! app since it started. Pure: every call is given the time (unix seconds), so the replay of
//! Prowlarr's recordings (`cargo xt compare appdown`, D-181) drives it step by step.
//!
//! As Prowlarr does (recorded, D-181 (2)): a failed sync or test of an app puts it in back-off on
//! the indexers' ladder ([`LADDER`]), one step up per failure, except in the first 15 minutes
//! after dredgr starts, when a failure puts it in none (Prowlarr's apps, unlike its indexers,
//! get no back-off then); a success steps it down by one and ends the back-off. While the app
//! is in back-off, the automatic syncs (after changes, and the schedule) skip it; the user's
//! sync and tests are always sent. Each app not disabled is synced whole every 6 hours
//! ([`SCHEDULE_S`]), counted from its last sync (the first 6 hours after the start).
//!
//! dredgr's own (declared in `verify/EXPLAINED.toml`): a sync an app missed while in back-off
//! is run as soon as the back-off ends, or at once when a test of the app passes, rather than at
//! the next full sync, which in Prowlarr may be 6 hours later; and every sync of an app is
//! whole, so the schedule counts from the app's last sync of any kind.

use std::collections::HashMap;

use crate::indexer::LADDER;

/// How often each app not disabled is synced whole (Prowlarr's `ApplicationIndexerSync`
/// task: every 360 minutes, recorded, D-181).
pub const SCHEDULE_S: i64 = 6 * 3600;

/// One app's health and schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppStatus {
    /// The step on [`LADDER`].
    pub level: usize,
    /// Unix seconds until which the automatic syncs skip the app.
    pub until: Option<i64>,
    /// Unix seconds of the first failure since the app last worked.
    pub failing_since: Option<i64>,
    /// The last failure: unix seconds and why (kept after the app works again).
    pub last_failure: Option<(i64, String)>,
    /// An automatic sync was skipped while the app was in back-off: one is run when it ends.
    pub missed: bool,
    /// Unix seconds of the app's last sync (of any kind, failed ones too) or of the schedule
    /// finding it in back-off; none since dredgr started.
    pub last_sync: Option<i64>,
    /// The last sync or test that reached an outcome: unix seconds, and whether it worked;
    /// none since dredgr started.
    pub last_check: Option<(i64, bool)>,
}

impl AppStatus {
    /// Until when the app is in back-off at `now`, if it is.
    pub fn disabled_until(&self, now: i64) -> Option<i64> {
        self.until.filter(|&u| u > now)
    }
}

/// Every app's [`AppStatus`] (`System::app_status`).
#[derive(Debug)]
pub struct Apps {
    /// Unix seconds dredgr started at: the schedule of an app not synced since counts from it.
    started: i64,
    apps: HashMap<u32, AppStatus>,
    /// Nothing is due before this (unix seconds): [`Apps::due`] is skipped until then.
    next: i64,
}

impl Apps {
    pub fn new(started: i64) -> Apps {
        Apps { started, apps: HashMap::new(), next: started + SCHEDULE_S }
    }

    /// The app's status (the default for one dredgr knows nothing of yet).
    pub fn get(&self, id: u32) -> AppStatus {
        self.apps.get(&id).cloned().unwrap_or_default()
    }

    /// When the schedule next syncs the app.
    pub fn next_sync(&self, id: u32) -> i64 {
        self.apps.get(&id).and_then(|s| s.last_sync).unwrap_or(self.started) + SCHEDULE_S
    }

    fn entry(&mut self, id: u32) -> &mut AppStatus {
        self.apps.entry(id).or_default()
    }

    /// Whether an automatic sync of the app at `now` is skipped because the app is in back-off;
    /// then it is owed one when the back-off ends.
    pub fn skip(&mut self, id: u32, now: i64) -> bool {
        let Some(s) = self.apps.get_mut(&id) else { return false };
        let Some(until) = s.disabled_until(now) else { return false };
        s.missed = true;
        self.next = self.next.min(until);
        true
    }

    /// A sync of the app is starting at `now`.
    pub fn syncing(&mut self, id: u32, now: i64) {
        self.entry(id).last_sync = Some(now);
        self.next = self.next.min(now + SCHEDULE_S);
    }

    /// A sync or test of the app failed at `now`; `grace` while dredgr has just started
    /// (`indexer::GRACE_S`): then no back-off.
    pub fn failed(&mut self, id: u32, now: i64, why: String, grace: bool) {
        let s = self.entry(id);
        s.failing_since.get_or_insert(now);
        s.last_failure = Some((now, why));
        s.last_check = Some((now, false));
        if !grace {
            s.level = (s.level + 1).min(LADDER.len() - 1);
            s.until = Some(now + LADDER[s.level] as i64);
        }
    }

    /// A sync (`synced`) or test of the app worked at `now`: the back-off ends and the ladder
    /// steps down. Whether a sync it missed in back-off is owed now (never after a sync: it was
    /// whole).
    pub fn worked(&mut self, id: u32, now: i64, synced: bool) -> bool {
        let s = self.entry(id);
        s.last_check = Some((now, true));
        s.level = s.level.saturating_sub(1);
        s.until = None;
        s.failing_since = None;
        let owed = s.missed && !synced;
        s.missed = false;
        owed
    }

    /// Forget the app (deleted, or changed: what failed was another app).
    pub fn forget(&mut self, id: u32) {
        self.apps.remove(&id);
    }

    /// Of the apps `ids` (those not disabled), the ones whose schedule is due at `now`, or
    /// whose back-off has ended with a sync owed; each is taken (its schedule counted from now,
    /// the owed sync cleared), so a second call finds them no more. Cheap until something can
    /// be due ([`Apps::wants`]).
    pub fn due(&mut self, now: i64, ids: &[u32]) -> Vec<u32> {
        let mut due = Vec::new();
        let mut next = i64::MAX;
        for &id in ids {
            let started = self.started;
            let s = self.entry(id);
            let scheduled = s.last_sync.unwrap_or(started) + SCHEDULE_S;
            let owed = s.missed && s.disabled_until(now).is_none();
            if scheduled <= now || owed {
                s.missed = false;
                s.last_sync = Some(now);
                due.push(id);
                next = next.min(now + SCHEDULE_S);
                continue;
            }
            next = next.min(scheduled);
            if s.missed {
                next = next.min(s.until.unwrap_or(now));
            }
        }
        // Apps not in `ids` (disabled) have nothing due; one enabled later is synced on its
        // change, which counts its schedule from then.
        self.next = if ids.is_empty() { now + SCHEDULE_S } else { next };
        due
    }

    /// Whether [`Apps::due`] may find something at `now`.
    pub fn wants(&self, now: i64) -> bool {
        now >= self.next
    }
}

#[cfg(test)]
mod tests;
