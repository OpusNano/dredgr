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
//! After each search Prowlarr's `/api/v1/indexerstatus` is read: the back-off is its
//! `disabledTill` less its `mostRecentFailure`. Written to
//! `verify/golden/<prowlarr>/test/ladder.json`. About 45 minutes, mostly waiting; nothing leaves
//! loopback; the run happens inside the rig namespace.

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
    started: Instant,
}

impl Run<'_> {
    fn secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// One indexer's steps; returns what each did.
    fn indexer(
        &self,
        site: &str,
        id: u64,
        ok_site: &Value,
        failing_site: &Value,
        steps: &[Step],
    ) -> Vec<Value> {
        let mut out = Vec::new();
        let mut since = 0u64;
        for (n, step) in steps.iter().enumerate() {
            if let Step::Until(at) = step {
                let wait = Duration::from_secs(*at).saturating_sub(self.started.elapsed());
                println!(
                    "[{:>5} s] {site}: waiting {} s, until {at} s after the start",
                    self.secs(),
                    wait.as_secs()
                );
                std::thread::sleep(wait);
                continue;
            }
            // Wait until the back-off, if any, has run out (and 3 s more for clocks).
            let status = status_of(self.key, id);
            let now = dredgr_server::indexer::unix_now();
            if let Some(till) = status["disabledTill"]
                .as_str()
                .and_then(unix)
                .filter(|&t| t + 3 > now && !matches!(step, Step::Test))
            {
                let wait = (till + 3 - now) as u64;
                println!(
                    "[{:>5} s] {site}: waiting {wait} s for the back-off to end",
                    self.secs()
                );
                std::thread::sleep(Duration::from_secs(wait));
            }
            let (next, between) = upstream(site, since);
            since = next;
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
            let sent = dredgr_server::indexer::unix_now();
            let r = if matches!(step, Step::Test) {
                let item = api(self.key, "GET", &format!("/api/v1/indexer/{id}"), None).body;
                api(self.key, "POST", "/api/v1/indexer/test", Some(&item))
            } else {
                http::get(
                    &rig::prowlarr_url(&format!(
                        "/{id}/api?{}&apikey={}",
                        encode(&[("t", "search"), ("q", &q)]),
                        self.key
                    )),
                    120,
                )
                .expect("feed")
            };
            std::thread::sleep(SETTLE);
            let status = status_of(self.key, id);
            let (next, up) = upstream(site, since);
            since = next;
            let backoff = match (
                status["disabledTill"].as_str().and_then(unix),
                status["mostRecentFailure"].as_str().and_then(unix),
            ) {
                (Some(till), Some(last)) if till > sent - 1 => json!(till - last),
                _ => Value::Null,
            };
            println!(
                "[{:>5} s] {site}: {step:?} -> {} ; back-off {backoff} ; status {status}",
                self.secs(),
                r.status
            );
            out.push(json!({
                "step": format!("{step:?}").to_lowercase(),
                "secs_since_prowlarr_start": self.secs(),
                "answer_status": r.status,
                "answer_body": if matches!(step, Step::Test) { json!(r.body.chars().take(600).collect::<String>()) } else { Value::Null },
                "upstream_between": between,
                "upstream": up,
                "status": status,
                "backoff_s": backoff,
            }));
        }
        out
    }
}

/// What each mode runs: (output file, the indexers with their steps).
fn plan(grace: bool) -> (&'static str, Vec<(&'static str, Vec<Step>)>) {
    use Step::{Fail, Test, Until, Work};
    if grace {
        // Two failures each, the second at these seconds after the start: within or past the
        // window in which Prowlarr does not escalate.
        let at = |name, second: u64| (name, vec![Until(second - 65), Fail, Fail]);
        return (
            "ladder-grace.json",
            vec![
                at("gracec", 300),
                at("graced", 600),
                at("gracee", 840),
                at("gracef", 880),
                at("graceg", 910),
                at("graceh", 960),
            ],
        );
    }
    (
        "ladder.json",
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
    )
}

pub fn run() -> bool {
    rig::ensure_contained();
    let grace = std::env::args().nth(3).as_deref() == Some("grace");
    let (file, plan) = plan(grace);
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

    let data = rig::run_dir().join(if grace {
        "prowlarr-ladder-grace"
    } else {
        "prowlarr-ladder"
    });
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    let started = Instant::now();
    eprintln!("Prowlarr {} is up", prowlarr.version);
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

    let run = Run { key: &key, started };
    let results: Vec<Vec<Value>> = std::thread::scope(|s| {
        let threads: Vec<_> = plan
            .iter()
            .zip(&ids)
            .map(|((site, steps), &id)| {
                let (run, ok_site, failing_site) = (&run, &ok_site, &failing_site);
                s.spawn(move || run.indexer(site, id, ok_site, failing_site, steps))
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("indexer thread"))
            .collect()
    });

    let mut doc = json!({ "prowlarr": version, "caps_page": caps });
    for (((site, _), id), steps) in plan.iter().zip(&ids).zip(results) {
        doc[*site] = json!({ "id": id, "steps": steps });
    }
    std::fs::write(
        dir.join(file),
        serde_json::to_string_pretty(&doc).expect("json") + "\n",
    )
    .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.join(file).display());
    true
}

/// Replays of `ladder.json` and `ladder-grace.json` through dredgr's back-off, on the recorded
/// times (D-167): each failure's back-off as long as Prowlarr's, a success ending it.
#[cfg(test)]
pub(crate) mod replay {
    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::{Failure, Indexer};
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
            let cfg = IndexerConfig { id: 1, name: site.clone(), definition: None, torznab: Some(Default::default()), newznab: None, base_url: "http://127.0.0.1:9/".into(), settings: Vec::new(), request_timeout_s: None, source: Default::default() };
            let ix = Indexer::new(cfg);
            for (n, step) in rec["steps"].as_array().expect("steps").iter().enumerate() {
                let t = START + step["secs_since_prowlarr_start"].as_i64().expect("secs");
                let failed = Err(Failure { message: "500".into(), upstream_429: None, unsupported: false, local: false });
                let what = step["step"].as_str().expect("step");
                match what {
                    "fail" => ix.record(&failed, t),
                    "test" => ix.record_test(&failed, t),
                    "work" => ix.record(&Ok(Default::default()), t),
                    other => panic!("unknown step {other}"),
                }
                let ours = ix.disabled(t).map(|(left, _)| left as i64);
                out.push((format!("{site} step {n} ({what}, {} s)", t - START), step["backoff_s"].as_i64(), ours));
            }
        }
        out
    }

    #[test]
    fn the_ladder_as_prowlarr_climbs_it() {
        let _grace = GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in ["ladder.json", "ladder-grace.json"] {
            let steps = replay(name);
            assert!(steps.len() >= 10, "{name}: {} steps", steps.len());
            for (label, theirs, ours) in steps {
                assert_eq!(ours, theirs, "{name}: {label}: the back-off in seconds, Prowlarr's then dredgr's");
            }
        }
    }
}
