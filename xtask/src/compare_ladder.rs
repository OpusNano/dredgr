//! `cargo xtask compare ladder`: the pinned Prowlarr's back-off ladder on repeated failures,
//! each one sent after the back-off of the one before has run out (API-c1, D-167), recorded as
//! golden data for dredgr's `indexer::LADDER`.
//!
//! Two Generic Torznab indexers on two mock sites whose caps always work and whose searches
//! answer 500 when failing:
//! - `laddera` starts failing at once (inside the first 15 minutes after Prowlarr started): three
//!   failures, then a search that works, then one failure more: whether a success resets the
//!   ladder, steps it down or leaves it. Then the same again from 17 minutes after the start.
//! - `ladderb` starts failing 16 minutes after Prowlarr started: two failures, a failing test in
//!   the back-off, two failures more, to see whether the ladder differs once Prowlarr has run a
//!   while and whether a failing test escalates it.
//!
//! `cargo xtask compare ladder grace` (`ladder-grace.json`, about 16 minutes): six indexers, each
//! failing twice, the second time at 300, 600, 840, 880, 910 and 960 s after the start: where the
//! window without escalation ends.
//!
//! `cargo xtask compare ladder long`: one indexer failing ten times in a row past the window,
//! then a success and two failures: the rungs above 3600 s and the cap.
//!
//! After each search Prowlarr's `/api/v1/indexerstatus` is read: the back-off is its
//! `disabledTill` less its `mostRecentFailure`. Nothing leaves loopback; the run happens inside
//! the rig namespace.
//!
//! Prowlarr runs on the stepped clock (CLK-a, D-171; `rig::Clock`): the waits for a back-off to
//! run out are clock steps, about 2 minutes a recording, written to `<stem>-stepped.json`. With
//! `real` it waits in real time as D-167 did (`ladder.json` about 45 minutes, `ladder-grace.json`
//! about 16); the test `the_stepped_clock_records_the_ladder_as_real_time_does` holds the two
//! kinds of recording equal.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, encode, mock};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for it to write the status.
const SETTLE: Duration = Duration::from_millis(2300);

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Make the site fail, wait out the back-off, search.
    Fail,
    /// Make the site work, wait out the back-off, search.
    Work,
    /// Wait until this many seconds after Prowlarr started.
    Until(u64),
    /// Prowlarr's "Test" button on the failing site, at once (in back-off): whether a failing
    /// test escalates the ladder.
    Test,
}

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
    all.as_array()
        .and_then(|a| {
            a.iter()
                .find(|s| s["indexerId"].as_u64() == Some(id))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// The site's requests since `since` in the mock's log: (seq after the last, entries).
pub(crate) fn upstream(site: &str, since: u64) -> (u64, Vec<Value>) {
    let log = mock(
        "GET",
        &format!("/__mock/log?site={site}&since={since}"),
        None,
    )
    .json()
    .as_array()
    .cloned()
    .unwrap_or_default();
    let next = log
        .iter()
        .filter_map(|e| e["seq"].as_u64())
        .max()
        .map_or(since, |s| s + 1);
    (
        next,
        log.into_iter()
            .map(|e| json!({"uri": e["uri"], "status": e["status"], "recv_us": e["recv_us"]}))
            .collect(),
    )
}

struct Run<'a> {
    key: &'a str,
    /// Unix seconds, as Prowlarr reads them, at which it answered first.
    start: i64,
    /// The stepped clock Prowlarr runs on; `None`: real time.
    clock: Option<&'a rig::Clock>,
}

/// One indexer's place in its plan.
struct Lane<'a> {
    site: &'a str,
    id: u64,
    steps: &'a [Step],
    next: usize,
    /// The mock log's sequence number after the last entry read.
    since: u64,
    out: Vec<Value>,
}

impl Run<'_> {
    /// Unix seconds as Prowlarr reads them.
    fn now(&self) -> i64 {
        self.clock.map_or_else(dredgr_server::indexer::unix_now, rig::Clock::now)
    }

    fn secs(&self) -> i64 {
        self.now() - self.start
    }

    /// When the lane's next step is due (Prowlarr's unix seconds): its `Until`, or once the
    /// back-off, if any, has run out (3 s more for clocks); a test at once.
    fn due(&self, lane: &Lane) -> i64 {
        let now = self.now();
        match lane.steps[lane.next] {
            Step::Until(at) => self.start + at as i64,
            Step::Test => now,
            Step::Fail | Step::Work => status_of(self.key, lane.id)["disabledTill"]
                .as_str()
                .and_then(unix)
                .map_or(now, |till| (till + 3).max(now)),
        }
    }

    /// Wait (real time) or step the clock until Prowlarr reads `t`.
    fn wait_until(&self, t: i64) {
        match self.clock {
            Some(clock) => clock.advance_to(t),
            None => {
                let wait = t - self.now();
                if wait > 0 {
                    std::thread::sleep(Duration::from_secs(wait as u64));
                }
            }
        }
    }

    /// Every lane's steps, the one due first next, one at a time: on the stepped clock the
    /// lanes share one clock, so none may jump past another's due step.
    fn all(&self, lanes: &mut [Lane], ok_site: &Value, failing_site: &Value) {
        loop {
            let Some((i, due)) = lanes
                .iter()
                .enumerate()
                .filter(|(_, l)| l.next < l.steps.len())
                .map(|(i, l)| (i, self.due(l)))
                .min_by_key(|&(_, due)| due)
            else {
                return;
            };
            let lane = &mut lanes[i];
            let wait = due - self.now();
            if wait > 0 {
                println!(
                    "[{:>6} s] {}: {} {wait} s, until {} s after the start",
                    self.secs(),
                    lane.site,
                    if self.clock.is_some() { "stepping" } else { "waiting" },
                    due - self.start
                );
                self.wait_until(due);
            }
            let step = lane.steps[lane.next];
            lane.next += 1;
            if !matches!(step, Step::Until(_)) {
                self.step(lane, lane.next - 1, step, ok_site, failing_site);
            }
        }
    }

    /// One step, now; what it did goes to the lane's `out`.
    fn step(&self, lane: &mut Lane, n: usize, step: Step, ok_site: &Value, failing_site: &Value) {
        let site = lane.site;
        let (next, between) = upstream(site, lane.since);
        lane.since = next;
        let cfg = if matches!(step, Step::Work) {
            ok_site
        } else {
            failing_site
        };
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{site}"),
            Some(&cfg.to_string()),
        );
        assert_eq!(r.status, 200, "mock rejected the site change: {}", r.body);
        let q = format!("{site} {n}");
        let sent = self.now();
        let sent_secs = sent - self.start;
        let r = if matches!(step, Step::Test) {
            let item = api(self.key, "GET", &format!("/api/v1/indexer/{}", lane.id), None).body;
            api(self.key, "POST", "/api/v1/indexer/test", Some(&item))
        } else {
            http::get(
                &rig::prowlarr_url(&format!(
                    "/{}/api?{}&apikey={}",
                    lane.id,
                    encode(&[("t", "search"), ("q", &q)]),
                    self.key
                )),
                120,
            )
            .expect("feed")
        };
        std::thread::sleep(SETTLE);
        let status = status_of(self.key, lane.id);
        let (next, up) = upstream(site, lane.since);
        lane.since = next;
        let backoff = match (
            status["disabledTill"].as_str().and_then(unix),
            status["mostRecentFailure"].as_str().and_then(unix),
        ) {
            (Some(till), Some(last)) if till > sent - 1 => json!(till - last),
            _ => Value::Null,
        };
        println!(
            "[{:>6} s] {site}: {step:?} -> {} ; back-off {backoff} ; status {status}",
            self.secs(),
            r.status
        );
        lane.out.push(json!({
            "step": format!("{step:?}").to_lowercase(),
            // After the step, as D-167's recordings have it; `sent_secs` when it was sent.
            "secs_since_prowlarr_start": self.secs(),
            "sent_secs": sent_secs,
            "answer_status": r.status,
            "answer_body": if matches!(step, Step::Test) { json!(r.body.chars().take(600).collect::<String>()) } else { Value::Null },
            "upstream_between": between,
            "upstream": up,
            "status": status,
            "backoff_s": backoff,
        }));
    }
}

/// What a recording runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The ladder from the start, success and test included (`ladder.json`).
    Ladder,
    /// Where the window without climbing ends (`ladder-grace.json`).
    Grace,
    /// The rungs above 3600 s: failures in a row past the window until the ladder stops
    /// climbing (`ladder-long-stepped.json`; days of waiting, so on the stepped clock only).
    Long,
}

/// What each mode runs: (output file stem, the indexers with their steps).
fn plan(mode: Mode) -> (&'static str, Vec<(&'static str, Vec<Step>)>) {
    use Step::{Fail, Test, Until, Work};
    match mode {
        Mode::Grace => {
            // Two failures each, the second at these seconds after the start: within or past
            // the window in which Prowlarr does not escalate.
            let at = |name, second: u64| (name, vec![Until(second - 65), Fail, Fail]);
            (
                "ladder-grace",
                vec![
                    at("gracec", 300),
                    at("graced", 600),
                    at("gracee", 840),
                    at("gracef", 880),
                    at("graceg", 910),
                    at("graceh", 960),
                ],
            )
        }
        Mode::Ladder => (
            "ladder",
            vec![
                (
                    "laddera",
                    vec![
                        Fail,
                        Fail,
                        Fail,
                        Work,
                        Fail,
                        Until(17 * 60),
                        Fail,
                        Fail,
                        Fail,
                        Work,
                        Fail,
                    ],
                ),
                (
                    "ladderb",
                    vec![Until(16 * 60), Fail, Fail, Test, Fail, Fail],
                ),
            ],
        ),
        // Ten failures from the first step reach a rung of 24 h and more if the ladder has one;
        // then a success and two failures: how far a success steps a long back-off down.
        Mode::Long => (
            "ladder-long",
            vec![(
                "ladderlong",
                [vec![Until(16 * 60)], vec![Fail; 10], vec![Work, Fail, Fail]].concat(),
            )],
        ),
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let words: Vec<String> = std::env::args().skip(3).collect();
    let has = |w: &str| words.iter().any(|a| a == w);
    if let Some(w) = words.iter().find(|w| !["grace", "long", "real"].contains(&w.as_str())) {
        eprintln!("compare ladder: unknown word {w:?} (grace, long, real)");
        return false;
    }
    let mode = if has("grace") {
        Mode::Grace
    } else if has("long") {
        Mode::Long
    } else {
        Mode::Ladder
    };
    // Real time only when asked (D-167's recordings, about 45 and 16 minutes); the stepped
    // clock otherwise (CLK-a, D-171).
    let stepped = !has("real");
    if mode == Mode::Long && !stepped {
        eprintln!("compare ladder long: days of real time; only on the stepped clock");
        return false;
    }
    let (stem, plan) = plan(mode);
    let file = format!("{stem}{}.json", if stepped { "-stepped" } else { "" });
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/test"));
    std::fs::create_dir_all(&dir).expect("golden dir");

    let caps = "tzcaps-all.xml";
    let ok_site = fixed_mock(caps, None, &answer(200, RSS, &page("tz-small.xml")));
    let failing_site = fixed_mock(caps, None, &answer(500, "text/plain", "broken"));
    for (site, _) in &plan {
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{site}"),
            Some(&ok_site.to_string()),
        );
        assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    }

    let data = rig::run_dir().join(format!("prowlarr-{}", file.trim_end_matches(".json")));
    let _ = std::fs::remove_dir_all(&data);
    let clock = stepped.then(|| rig::Clock::new(&data));
    let prowlarr = rig::start_prowlarr_clocked(&data, clock.as_ref());
    let real_start = Instant::now();
    eprintln!("Prowlarr {} is up{}", prowlarr.version, if stepped { " on the stepped clock" } else { "" });
    let key = prowlarr.key.clone();

    let schema = api(&key, "GET", "/api/v1/indexer/schema", None)
        .json()
        .as_array()
        .cloned()
        .expect("schema array");
    let mut ids = Vec::new();
    for (site, _) in &plan {
        let url = format!("http://127.0.7.1:{}/site/{site}", rig::MOCK_PORT);
        let item = crate::compare_newznab::generic_item(&schema, "Torznab", site, &url, None, None);
        let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        assert_eq!(
            r.status, 201,
            "adding {site} failed: {} {:.600}",
            r.status, r.body
        );
        ids.push(r.json()["id"].as_u64().expect("id"));
    }

    // The start as Prowlarr reads it, less the time the indexers took to add (as D-167's
    // recordings counted from Prowlarr's first answer).
    let start = clock.as_ref().map_or_else(dredgr_server::indexer::unix_now, rig::Clock::now)
        - real_start.elapsed().as_secs() as i64;
    let run = Run { key: &key, start, clock: clock.as_ref() };
    let mut lanes: Vec<Lane> = plan
        .iter()
        .zip(&ids)
        .map(|((site, steps), &id)| Lane { site, id, steps, next: 0, since: 0, out: Vec::new() })
        .collect();
    run.all(&mut lanes, &ok_site, &failing_site);

    let mut doc = json!({ "prowlarr": version, "caps_page": caps, "clock": if stepped { "stepped" } else { "real" } });
    for lane in lanes {
        doc[lane.site] = json!({ "id": lane.id, "steps": lane.out });
    }
    if let Some(clock) = &clock {
        doc["clock_offset_s"] = json!(clock.offset());
        println!("\nreal time {} s, Prowlarr's clock moved {} s ahead", real_start.elapsed().as_secs(), clock.offset());
    }
    std::fs::write(
        dir.join(&file),
        serde_json::to_string_pretty(&doc).expect("json") + "\n",
    )
    .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.join(&file).display());
    true
}

/// Replays of `ladder.json` and `ladder-grace.json` through dredgr's back-off, on the recorded
/// times (D-167): each failure's back-off as long as Prowlarr's, a success ending it.
#[cfg(test)]
pub(crate) mod replay {
    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::{Failure, Indexer, UnixMs};
    use serde_json::Value;

    use crate::rig;

    /// Held by every replay that sets the process-wide grace (`start_grace`), so tests running
    /// at once do not move each other's.
    pub(crate) static GRACE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Where the simulated Prowlarr started, in unix seconds: long before any real clock reading,
    /// so the grace set here touches no other test.
    const START: i64 = 1_000_000;

    fn golden(name: &str) -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/test/{name}"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xtask compare ladder`", path.display()))).expect("json")
    }

    /// Every indexer of a recording through a fresh dredgr indexer: (label, Prowlarr's back-off,
    /// dredgr's) for each step.
    fn replay(name: &str) -> Vec<(String, Option<i64>, Option<i64>)> {
        dredgr_server::indexer::start_grace(std::time::UNIX_EPOCH + std::time::Duration::from_secs(START as u64));
        let g = golden(name);
        let mut out = Vec::new();
        for (site, rec) in g.as_object().expect("object").iter().filter(|(_, v)| v["steps"].is_array()) {
            let cfg = IndexerConfig { id: 1, name: site.clone(), definition: None, torznab: Some(Default::default()), native: None, newznab: None, base_url: "http://127.0.0.1:9/".into(), settings: Vec::new(), request_timeout_s: None, tags: Vec::new(), sync_profile: 1, options: Default::default(), source: Default::default() };
            let ix = Indexer::new(cfg);
            for (n, step) in rec["steps"].as_array().expect("steps").iter().enumerate() {
                let t = START + step["secs_since_prowlarr_start"].as_i64().expect("secs");
                let failed = Err(Failure { message: "500".into(), upstream_429: None, unsupported: false, local: false, status: None, no_backoff: false, login_rejected: false });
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
        for name in ["ladder.json", "ladder-grace.json", "ladder-stepped.json", "ladder-grace-stepped.json", "ladder-long-stepped.json"] {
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
                (site.clone(), steps.map(|s| (s["step"].as_str().expect("step").to_string(), s["answer_status"].as_i64().expect("status"), s["backoff_s"].as_i64())).collect())
            })
            .collect()
    }

    /// The stepped clock (CLK-a, D-171) is valid for Prowlarr's back-off: the recordings made on it
    /// equal D-167's in real time rung for rung, the window after start included.
    #[test]
    fn the_stepped_clock_records_the_ladder_as_real_time_does() {
        for (real, stepped) in [("ladder.json", "ladder-stepped.json"), ("ladder-grace.json", "ladder-grace-stepped.json")] {
            assert_eq!(golden(real)["clock"], serde_json::Value::Null, "{real} is D-167's real-time recording");
            assert_eq!(golden(stepped)["clock"], "stepped", "{stepped}");
            assert_eq!(rungs(stepped), rungs(real), "{stepped} against {real}");
        }
        // The rungs above 3600 s: observed only on the stepped clock.
        let long = rungs("ladder-long-stepped.json");
        let backoffs: Vec<_> = long[0].1.iter().map(|(_, _, b)| *b).collect();
        let ladder: Vec<_> = dredgr_server::indexer::LADDER[1..].iter().map(|&s| Some(s as i64)).collect();
        assert_eq!(backoffs[..ladder.len()], ladder[..], "ladder-long-stepped.json climbs dredgr's LADDER");
    }
}
