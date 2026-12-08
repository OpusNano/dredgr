//! The model against Prowlarr's recordings of Sonarr down (`cargo xt compare appdown`),
//! and its rules one by one.

use serde_json::Value;

use super::*;

const SONARR: u32 = 1;
const START: i64 = 1_000_000;

/// What dredgr does at one moment of the replay: which requests reach Sonarr.
#[derive(Default)]
struct Replay {
    apps: Option<Apps>,
    /// Whether Sonarr is down now.
    down: bool,
    /// Times (seconds after the start) at which dredgr asked Sonarr something.
    contacts: Vec<i64>,
}

impl Replay {
    fn apps(&mut self) -> &mut Apps {
        self.apps.get_or_insert_with(|| Apps::new(START))
    }

    /// A request reaching Sonarr at `t` (seconds after the start), with its outcome; whether a
    /// sync it missed is owed.
    fn ask(&mut self, t: i64, synced: bool) -> bool {
        self.contacts.push(t);
        let (now, down) = (START + t, self.down);
        let apps = self.apps();
        if down {
            apps.failed(SONARR, now, "connection closed".into(), t < crate::indexer::GRACE_S);
            false
        } else {
            apps.worked(SONARR, now, synced)
        }
    }

    /// A sync the user asked for: always sent.
    fn user_sync(&mut self, t: i64) {
        self.apps().syncing(SONARR, START + t);
        self.ask(t, true);
    }

    /// An automatic sync (after a change, the schedule, or owed): skipped in back-off.
    fn auto_sync(&mut self, t: i64) {
        if !self.apps().skip(SONARR, START + t) {
            self.user_sync(t);
        }
    }

    /// A test (the user's, or test all): always sent; a sync it owes runs at once.
    fn test(&mut self, t: i64) {
        if self.ask(t, false) {
            self.auto_sync(t);
        }
    }

    /// The schedule, ticking as dredgr's sweep does (every 15 s) from `from` to `to`.
    fn tick(&mut self, from: i64, to: i64) {
        let mut t = from;
        while t < to {
            if self.apps().wants(START + t) && !self.apps().due(START + t, &[SONARR]).is_empty() {
                self.auto_sync(t);
            }
            t += crate::transport::IDLE_SWEEP.as_secs() as i64;
        }
    }

    /// What the health checks say of Sonarr at `t`: "-", "failing" or "long".
    fn health(&self, t: i64) -> &'static str {
        let s = self.apps.as_ref().map(|a| a.get(SONARR)).unwrap_or_default();
        match s.failing_since {
            None => "-",
            Some(since) if START + t - since >= crate::native::health::FAILING_LONG_S => "long",
            Some(_) => "failing",
        }
    }
}

fn golden(mode: &str) -> Value {
    let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
    let prowlarr = pins
        .lines()
        .find_map(|l| l.strip_prefix("PROWLARR_VERSION="))
        .expect("pinned")
        .trim()
        .trim_matches('"')
        .to_string();
    let path =
        format!("{}/../../verify/golden/prowlarr-{prowlarr}/sync/appdown-{mode}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).expect("appdown golden: run `cargo xt compare appdown`"))
        .expect("json")
}

/// Prowlarr's health for Sonarr at a step, in the replay's words.
fn prowlarr_health(step: &Value) -> &'static str {
    let messages: Vec<&str> = step["health"]
        .as_array()
        .expect("health")
        .iter()
        .filter_map(|h| h["message"].as_str())
        .filter(|m| m.contains("Sonarr"))
        .collect();
    if messages.iter().any(|m| m.contains("more than 6 hours")) {
        "long"
    } else if messages.is_empty() {
        "-"
    } else {
        "failing"
    }
}

/// Replay each recording's steps through the model, as dredgr's API would be asked them:
/// Prowlarr's "a full sync" is the user's sync (`POST /apps/{id}/sync`), a test or test all a
/// test, an indexer added or renamed an automatic sync, "the scheduled sync" the schedule; the
/// schedule ticks between the steps. Then compare, step by step, whether dredgr asked Sonarr
/// anything (a refused connection leaves no trace in the recording: those steps are not
/// compared) and what the health checks say of it. Every difference is one of those declared
/// in `verify/EXPLAINED.toml` (`app-backoff-*`), named here by step.
#[test]
fn sonarr_down_as_prowlarr_saw_it() {
    for mode in ["closed", "refused", "error"] {
        let g = golden(mode);
        let steps = g["steps"].as_array().expect("steps");
        assert_eq!(steps.len(), 29, "{mode}: the recording's steps changed: review the replay");
        let mut r = Replay::default();
        let mut prev = 0;
        let mut contact_diffs = Vec::new();
        let mut health_diffs = Vec::new();
        let mut between = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let t = step["t_s"].as_i64().expect("t_s");
            let name = step["step"].as_str().expect("step");
            let before = r.contacts.len();
            r.tick(prev, t);
            between.extend(r.contacts.drain(before..));
            r.down = step["sonarr_down"].as_bool().expect("down");
            if i == 0 {
                assert!(name.contains("Sonarr and Radarr added"), "{name}");
                // Prowlarr tests an app before saving it; then the sync of its add.
                r.test(t);
                r.auto_sync(t);
            } else if name.contains("the scheduled sync") {
                r.tick(t, t + 1);
            } else {
                if name.contains("a full sync") {
                    r.user_sync(t);
                }
                if name.contains("test all") || name.contains("own test") {
                    r.test(t);
                }
                if name.contains("indexer 1 renamed")
                    || name.contains("indexer 2 renamed")
                    || name.contains("indexer 3 renamed")
                    || name.contains("indexer 3 added")
                {
                    r.auto_sync(t);
                }
            }
            let dredgr = r.contacts.len() > before;
            let prowlarr = step["sent_to_apps"].as_array().expect("sent").iter().any(|a| a["app"] == "sonarr");
            let traceless = mode == "refused" && r.down;
            if !traceless && dredgr != prowlarr {
                contact_diffs.push(i);
            }
            let (dh, ph) = (r.health(t), prowlarr_health(step));
            if dh != ph {
                // dredgr reports a failure at once (Prowlarr waits for the back-off and lags an
                // event) and clears it at once (Prowlarr lags an event): never the reverse kind.
                assert!(
                    matches!((dh, ph), ("failing" | "long", "-") | ("-", "failing" | "long")),
                    "{mode} step {i} ({name}): dredgr {dh}, Prowlarr {ph}"
                );
                health_diffs.push(i);
            }
            prev = t;
        }
        // 17 ("Sonarr up, at once: a full sync"): the user's sync is sent in back-off
        // (`app-backoff-user`); Prowlarr's skipped it. 28 ("the scheduled sync"): dredgr's
        // schedule counts from Sonarr's last sync, the whole sync of step 27
        // (`app-backoff-schedule`), so it is not due yet.
        assert_eq!(contact_diffs, [17, 28], "{mode}: the steps where dredgr and Prowlarr differ in asking Sonarr");
        assert_eq!(r.apps().next_sync(SONARR), START + steps[27]["t_s"].as_i64().expect("t") + SCHEDULE_S, "{mode}");
        // 2 to 6 and 22: Sonarr failing, reported at once (`app-backoff-health`); 17, 18 and 25:
        // Sonarr working again, cleared at once (17: the user's sync worked).
        assert_eq!(health_diffs, [2, 3, 4, 5, 6, 17, 18, 22, 25], "{mode}: the steps where the health differs");
        // Between the steps nothing was due: each sync of Sonarr came within 6 h of the one
        // before, and the syncs it skipped in back-off were owed only until step 17's sync.
        assert_eq!(between, Vec::<i64>::new(), "{mode}: syncs between the steps");
    }
}

#[test]
fn the_ladder_and_no_backoff_after_start() {
    let mut a = Apps::new(START);
    a.failed(SONARR, START + 10, "down".into(), true);
    let s = a.get(SONARR);
    assert_eq!((s.level, s.until, s.failing_since), (0, None, Some(START + 10)), "no back-off in the first 15 minutes");
    assert!(!a.skip(SONARR, START + 11));
    for (n, secs) in LADDER.iter().enumerate().skip(1) {
        let now = START + 1000 + n as i64;
        a.failed(SONARR, now, format!("down {n}"), false);
        let s = a.get(SONARR);
        assert_eq!((s.level, s.until), (n, Some(now + *secs as i64)));
        assert_eq!(s.failing_since, Some(START + 10), "failing since the first failure");
        assert_eq!(s.last_failure, Some((now, format!("down {n}"))));
    }
    a.failed(SONARR, START + 2000, "again".into(), false);
    assert_eq!(a.get(SONARR).level, LADDER.len() - 1, "the top step is kept");
    assert_eq!(a.get(SONARR).last_check, Some((START + 2000, false)), "a failure is a check");
    assert!(!a.worked(SONARR, START + 2100, false), "nothing missed");
    let s = a.get(SONARR);
    assert_eq!(
        (s.level, s.until, s.failing_since),
        (LADDER.len() - 2, None, None),
        "a success: one step down, the back-off ended"
    );
    assert_eq!(s.last_failure, Some((START + 2000, "again".into())), "the last failure is kept");
    assert_eq!(s.last_check, Some((START + 2100, true)), "the passing check is kept");
    let mut fresh = Apps::new(START);
    assert!(!fresh.worked(SONARR, START + 5, false), "nothing missed by an app never failing");
    assert_eq!(
        fresh.get(SONARR),
        AppStatus { last_check: Some((START + 5, true)), ..AppStatus::default() },
        "an app that never failed keeps its passing check"
    );
}

#[test]
fn a_skipped_sync_is_owed_until_a_success_or_the_backoffs_end() {
    let mut a = Apps::new(START);
    a.syncing(SONARR, START + 1000);
    a.failed(SONARR, START + 1000, "down".into(), false);
    assert!(a.skip(SONARR, START + 1010), "in back-off until 1060");
    assert!(a.get(SONARR).missed);
    assert!(a.wants(START + 1060) && !a.wants(START + 1059), "wakes when the back-off ends");
    assert!(a.due(START + 1059, &[SONARR]).is_empty());
    assert_eq!(a.due(START + 1060, &[SONARR]), [SONARR], "owed at the back-off's end");
    assert!(a.due(START + 1061, &[SONARR]).is_empty(), "taken once");
    assert!(!a.get(SONARR).missed);

    a.failed(SONARR, START + 1100, "down".into(), false);
    assert!(a.skip(SONARR, START + 1101));
    assert!(a.worked(SONARR, START, false), "a passing test owes the missed sync");
    a.failed(SONARR, START + 1200, "down".into(), false);
    assert!(a.skip(SONARR, START + 1201));
    assert!(!a.worked(SONARR, START, true), "a working sync was whole");
    assert!(!a.get(SONARR).missed);
    assert!(!a.skip(SONARR, START + 1202), "not in back-off: sent");
}

#[test]
fn the_schedule_every_six_hours_from_the_last_sync() {
    let mut a = Apps::new(START);
    const B: u32 = 2;
    assert!(!a.wants(START + SCHEDULE_S - 1) && a.wants(START + SCHEDULE_S), "the first 6 h after the start");
    assert_eq!(a.next_sync(SONARR), START + SCHEDULE_S);
    a.syncing(SONARR, START + 100);
    assert_eq!(a.due(START + SCHEDULE_S, &[SONARR, B]), [B], "Sonarr synced at 100 is due at 100 + 6 h");
    assert!(!a.wants(START + SCHEDULE_S + 99) && a.wants(START + SCHEDULE_S + 100));
    assert_eq!(a.due(START + SCHEDULE_S + 100, &[SONARR, B]), [SONARR]);
    assert_eq!(a.next_sync(B), START + 2 * SCHEDULE_S);
    for _ in 0..8 {
        a.failed(SONARR, START + SCHEDULE_S + 100, "down".into(), false);
    }
    let until = a.get(SONARR).until.expect("in back-off");
    assert!(until > START + 2 * SCHEDULE_S + 100, "a back-off longer than the schedule's period");
    let due = START + 2 * SCHEDULE_S + 100;
    assert_eq!(a.due(due, &[SONARR]), [SONARR], "taken when due in back-off");
    assert!(a.skip(SONARR, due), "the schedule's sync is skipped in back-off");
    assert!(!a.wants(until - 1) && a.wants(until));
    assert_eq!(a.due(until, &[SONARR]), [SONARR], "owed when the back-off ends");
    let mut b = Apps::new(START);
    assert!(b.due(START + SCHEDULE_S, &[]).is_empty(), "disabled apps (not in `ids`) never due");
    assert!(!b.wants(START + 2 * SCHEDULE_S - 1), "with none, nothing until one is synced");
    b.syncing(B, START + SCHEDULE_S + 5);
    assert!(b.wants(START + 2 * SCHEDULE_S + 5));
    b.forget(B);
    assert_eq!(b.get(B), AppStatus::default());
}
