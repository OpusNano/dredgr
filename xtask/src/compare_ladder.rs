//! `cargo xtask compare ladder`: the pinned Prowlarr's back-off ladder on repeated failures,
//! each one sent after the back-off of the one before has run out, recorded as
//! golden data for dredgr's `indexer::LADDER`.
//!
//! The scenarios, stored in the goldens (`crate::scenario`), run Generic Torznab indexers on mock
//! sites whose caps always work and whose searches answer 500 when failing:
//! - `ladder-stepped.json`: `laddera` starts failing at once (inside the first 15 minutes after
//!   Prowlarr started): three failures, then a search that works, then one failure more: whether
//!   a success resets the ladder, steps it down or leaves it. Then the same again from 17 minutes
//!   after the start. `ladderb` starts failing 16 minutes after Prowlarr started: two failures, a
//!   failing test in the back-off, two failures more, to see whether the ladder differs once
//!   Prowlarr has run a while and whether a failing test escalates it.
//! - `grace` (`ladder-grace-stepped.json`): six indexers, each failing twice, the second time at
//!   300, 600, 840, 880, 910 and 960 s after the start: where the window without escalation ends.
//! - `long` (`ladder-long-stepped.json`): one indexer failing ten times in a row past the window,
//!   then a success and two failures: the rungs above 3600 s and the cap.
//!
//! After each search Prowlarr's `/api/v1/indexerstatus` is read: the back-off is its
//! `disabledTill` less its `mostRecentFailure`. Nothing leaves loopback; the run happens inside
//! the rig namespace.
//!
//! Prowlarr runs on the stepped clock (`rig::Clock`): the waits for a back-off to run out are
//! clock steps. With `real` it waits in real time (`ladder.json`, `ladder-grace.json`); the test
//! `the_stepped_clock_records_the_ladder_as_real_time_does` holds the two kinds of recording
//! equal.

use serde_json::{Value, json};

use crate::compare::{api, mock};

/// Unix seconds of an RFC 3339 time as Prowlarr writes it (`2026-11-16T17:01:02Z`, with or
/// without fractions).
pub(crate) fn unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' || !s.ends_with('Z') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = dredgr_engine::date::days_from_civil(n(0..4)?, n(5..7)? as u32, n(8..10)? as u32);
    Some(days * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?)
}

pub(crate) fn status_of(key: &str, id: u64) -> Value {
    let all = api(key, "GET", "/api/v1/indexerstatus", None).json();
    all.as_array().and_then(|a| a.iter().find(|s| s["indexerId"].as_u64() == Some(id)).cloned()).unwrap_or(Value::Null)
}

/// The site's requests since `since` in the mock's log: (seq after the last, entries).
pub(crate) fn upstream(site: &str, since: u64) -> (u64, Vec<Value>) {
    let log = mock("GET", &format!("/__mock/log?site={site}&since={since}"), None)
        .json()
        .as_array()
        .cloned()
        .unwrap_or_default();
    let next = log.iter().filter_map(|e| e["seq"].as_u64()).max().map_or(since, |s| s + 1);
    (next, log.into_iter().map(|e| json!({"uri": e["uri"], "status": e["status"], "recv_us": e["recv_us"]})).collect())
}

pub fn run() -> bool {
    crate::scenario::run_topic(
        "ladder",
        &[
            ("", "test/ladder-stepped.json"),
            ("grace", "test/ladder-grace-stepped.json"),
            ("long", "test/ladder-long-stepped.json"),
        ],
    )
}

/// Replays of `ladder.json` and `ladder-grace.json` through dredgr's back-off, on the recorded
/// times: each failure's back-off as long as Prowlarr's, a success ending it.
#[cfg(test)]
pub(crate) mod replay {
    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::{Failure, Indexer, UnixMs};
    use serde_json::Value;

    /// Held by every replay that sets the process-wide grace (`start_grace`), so tests running
    /// at once do not move each other's.
    pub(crate) static GRACE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Where the simulated Prowlarr started, in unix seconds: long before any real clock reading,
    /// so the grace set here touches no other test.
    const START: i64 = 1_000_000;

    fn golden(name: &str) -> Value {
        crate::compare::golden_json(&format!("test/{name}"), "ladder")
    }

    /// Every indexer of a recording through a fresh dredgr indexer: (label, Prowlarr's back-off,
    /// dredgr's) for each step.
    fn replay(name: &str) -> Vec<(String, Option<i64>, Option<i64>)> {
        dredgr_server::indexer::start_grace(std::time::UNIX_EPOCH + std::time::Duration::from_secs(START as u64));
        let g = golden(name);
        let mut out = Vec::new();
        for (site, rec) in g.as_object().expect("object").iter().filter(|(_, v)| v["steps"].is_array()) {
            let cfg = IndexerConfig {
                name: site.clone(),
                torznab: Some(Default::default()),
                ..IndexerConfig::test(1, "http://127.0.0.1:9/")
            };
            let ix = Indexer::new(cfg);
            for (n, step) in rec["steps"].as_array().expect("steps").iter().enumerate() {
                let t = START + step["secs_since_prowlarr_start"].as_i64().expect("secs");
                let failed = Err(Failure {
                    message: "500".into(),
                    upstream_429: None,
                    unsupported: false,
                    local: false,
                    status: None,
                    no_backoff: false,
                    login_rejected: false,
                });
                let what = step["step"].as_str().expect("step");
                match what {
                    "fail" => ix.record(&failed, UnixMs::from_s(t)),
                    "test" => ix.record_test(&failed, UnixMs::from_s(t)),
                    "work" => ix.record(&Ok(Default::default()), UnixMs::from_s(t)),
                    other => panic!("unknown step {other}"),
                }
                let ours = ix.disabled(UnixMs::from_s(t)).map(|(left, _)| left as i64);
                out.push((format!("{site} step {n} ({what}, {} s)", t - START), step["backoff_s"].as_i64(), ours));
            }
        }
        out
    }

    #[test]
    fn the_ladder_as_prowlarr_climbs_it() {
        let _grace = GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in [
            "ladder.json",
            "ladder-grace.json",
            "ladder-stepped.json",
            "ladder-grace-stepped.json",
            "ladder-long-stepped.json",
        ] {
            let steps = replay(name);
            assert!(steps.len() >= 10, "{name}: {} steps", steps.len());
            for (label, theirs, ours) in steps {
                assert_eq!(ours, theirs, "{name}: {label}: the back-off in seconds, Prowlarr's then dredgr's");
            }
        }
    }

    /// One step of a recording: what it was, Prowlarr's answer, the back-off.
    type Rung = (String, i64, Option<i64>);

    /// What each step did in a recording, per indexer.
    fn rungs(name: &str) -> Vec<(String, Vec<Rung>)> {
        let g = golden(name);
        g.as_object()
            .expect("object")
            .iter()
            .filter(|(_, v)| v["steps"].is_array())
            .map(|(site, rec)| {
                let steps = rec["steps"].as_array().expect("steps").iter();
                (
                    site.clone(),
                    steps
                        .map(|s| {
                            (
                                s["step"].as_str().expect("step").to_string(),
                                s["answer_status"].as_i64().expect("status"),
                                s["backoff_s"].as_i64(),
                            )
                        })
                        .collect(),
                )
            })
            .collect()
    }

    /// The stepped clock is valid for Prowlarr's back-off: the recordings made on it
    /// equal those made in real time rung for rung, the window after start included.
    #[test]
    fn the_stepped_clock_records_the_ladder_as_real_time_does() {
        for (real, stepped) in
            [("ladder.json", "ladder-stepped.json"), ("ladder-grace.json", "ladder-grace-stepped.json")]
        {
            assert_eq!(golden(real)["clock"], "real", "{real} is the real-time recording");
            assert_eq!(golden(stepped)["clock"], "stepped", "{stepped}");
            assert_eq!(rungs(stepped), rungs(real), "{stepped} against {real}");
        }
        let long = rungs("ladder-long-stepped.json");
        let backoffs: Vec<_> = long[0].1.iter().map(|(_, _, b)| *b).collect();
        let ladder: Vec<_> = dredgr_server::indexer::LADDER[1..].iter().map(|&s| Some(s as i64)).collect();
        assert_eq!(backoffs[..ladder.len()], ladder[..], "ladder-long-stepped.json climbs dredgr's LADDER");
    }
}
