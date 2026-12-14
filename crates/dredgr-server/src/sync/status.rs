//! The apps' health, back-off and schedule, in memory: what dredgr knows of each
//! app since it started. Pure: every call is given the time (unix seconds), so the replay of
//! Prowlarr's recordings (`cargo xt compare appdown`) drives it step by step.
//!
//! As Prowlarr does (recorded): a failed sync or test of an app puts it in back-off on
//! the indexers' ladder ([`LADDER`]), one step up per failure, except in the first 15 minutes
//! after dredgr starts, when a failure puts it in none (Prowlarr's apps, unlike its indexers,
//! get no back-off then); a success steps it down by one and ends the back-off. While the app
//! is in back-off, the automatic syncs (after changes, and the schedule) skip it; the user's
//! sync and tests are always sent. Each app not disabled is synced whole every 6 hours
//! ([`SCHEDULE_S`]), counted from its last sync (the first 6 hours after the start).

use std::collections::HashMap;

use crate::indexer::LADDER;

/// How often each app not disabled is synced whole (Prowlarr's `ApplicationIndexerSync`
/// task: every 360 minutes, recorded).
pub const SCHEDULE_S: i64 = 6 * 3600;

/// One app's health and schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppStatus {
    pub level: usize,
    pub until: Option<i64>,
    pub failing_since: Option<i64>,
    pub last_failure: Option<(i64, String)>,
    pub missed: bool,
    pub last_sync: Option<i64>,
    pub last_check: Option<(i64, bool)>,
}

impl AppStatus {
    pub fn disabled_until(&self, now: i64) -> Option<i64> {
        self.until.filter(|&u| u > now)
    }
}

#[derive(Debug)]
pub struct Apps {
    started: i64,
    apps: HashMap<u32, AppStatus>,
    next: i64,
}

impl Apps {
    pub fn new(started: i64) -> Apps {
        Apps { started, apps: HashMap::new(), next: started + SCHEDULE_S }
    }

    pub fn get(&self, id: u32) -> AppStatus {
        self.apps.get(&id).cloned().unwrap_or_default()
    }

    pub fn next_sync(&self, id: u32) -> i64 {
        self.apps.get(&id).and_then(|s| s.last_sync).unwrap_or(self.started) + SCHEDULE_S
    }

    fn entry(&mut self, id: u32) -> &mut AppStatus {
        self.apps.entry(id).or_default()
    }

    pub fn skip(&mut self, id: u32, now: i64) -> bool {
        let Some(s) = self.apps.get_mut(&id) else { return false };
        let Some(until) = s.disabled_until(now) else { return false };
        s.missed = true;
        self.next = self.next.min(until);
        true
    }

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

    pub fn forget(&mut self, id: u32) {
        self.apps.remove(&id);
    }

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
        self.next = if ids.is_empty() { now + SCHEDULE_S } else { next };
        due
    }

    pub fn wants(&self, now: i64) -> bool {
        now >= self.next
    }
}

#[cfg(test)]
mod tests;
