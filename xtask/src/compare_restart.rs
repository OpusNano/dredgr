//! `cargo xtask compare restart`: whether the pinned Prowlarr keeps an indexer's back-off and
//! its place on the ladder across a restart, recorded as golden data for dredgr's
//! own.
//!
//! Four Generic Torznab indexers, each on a mock site of its own host (Prowlarr spaces requests
//! per host), all added while their sites work, then:
//! - `restarta` answers 429 with `Retry-After: 3600`: one search at the start;
//! - `restartb` answers 500: one search at the start, one 16 minutes after it (past Prowlarr's
//!   15 minutes without climbing), so it is in a 300 s back-off when Prowlarr stops;
//! - `restartc` answers 500: two searches from 16 minutes on (60 s, then 300 s), so it stands on
//!   the ladder's second step when Prowlarr stops;
//! - `restartd` works throughout: the control, searched at once after the restart.
//!
//! Then Prowlarr is stopped (SIGTERM, as a service stop sends it) and started again on the same
//! data directory. At once after it answers: `/api/v1/indexerstatus`, a search to `restarta`,
//! `restartb` and `restartd`, each with the requests its site got. Then `restartc` fails once more
//! after its back-off ran out: 60 s says the ladder was reset, 300 s that it was kept and the new
//! process's window without climbing applies, 900 s that it was kept and no window applies.
//!
//! Written to `verify/golden/<prowlarr>/test/restart.json`. Nothing leaves loopback; the run
//! happens inside the rig namespace.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, encode, mock, scrub_key};
use crate::compare_ladder::{status_of, unix, upstream};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for it to write the status.
const SETTLE: Duration = Duration::from_millis(2300);

const SITES: [&str; 4] = ["restarta", "restartb", "restartc", "restartd"];

struct Run {
    key: String,
    /// When the first Prowlarr process answered.
    started: Instant,
    /// When the second one answered, once it has.
    restarted: Option<Instant>,
    ids: Vec<u64>,
    /// Per site: the mock log's next sequence number.
    since: Vec<u64>,
    steps: Vec<Value>,
}

fn site_url(n: usize) -> String {
    format!("http://127.0.8.{}:{}/site/{}", n + 1, rig::MOCK_PORT, SITES[n])
}

impl Run {
    fn secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    fn wait_until(&self, at: u64) {
        let wait = Duration::from_secs(at).saturating_sub(self.started.elapsed());
        println!("[{:>5} s] waiting {} s, until {at} s after the first start", self.secs(), wait.as_secs());
        std::thread::sleep(wait);
    }

    /// Wait until site `n`'s back-off, as Prowlarr reports it, has run out (3 s more for clocks).
    fn wait_backoff(&self, n: usize) {
        let now = dredgr_server::indexer::unix_now();
        if let Some(till) =
            status_of(&self.key, self.ids[n])["disabledTill"].as_str().and_then(unix).filter(|&t| t + 3 > now)
        {
            let wait = (till + 3 - now) as u64;
            println!("[{:>5} s] {}: waiting {wait} s for the back-off to end", self.secs(), SITES[n]);
            std::thread::sleep(Duration::from_secs(wait));
        }
    }

    /// One search to site `n`'s indexer, recorded with what the site got meanwhile.
    fn search(&mut self, n: usize, label: &str) {
        let (site, id) = (SITES[n], self.ids[n]);
        let (next, between) = upstream(site, self.since[n]);
        self.since[n] = next;
        let sent = dredgr_server::indexer::unix_now();
        let q = format!("{site} {}", self.steps.len());
        let r = http::get(
            &rig::prowlarr_url(&format!("/{id}/api?{}&apikey={}", encode(&[("t", "search"), ("q", &q)]), self.key)),
            120,
        )
        .expect("feed");
        std::thread::sleep(SETTLE);
        let status = status_of(&self.key, id);
        let (next, up) = upstream(site, self.since[n]);
        self.since[n] = next;
        let backoff =
            match (status["disabledTill"].as_str().and_then(unix), status["mostRecentFailure"].as_str().and_then(unix))
            {
                (Some(till), Some(last)) if till > sent - 1 => json!(till - last),
                _ => Value::Null,
            };
        println!(
            "[{:>5} s] {site} {label}: {} (Retry-After {:?}); asked {} times; back-off {backoff}",
            self.secs(),
            r.status,
            r.header("Retry-After"),
            up.len()
        );
        self.steps.push(json!({
            "site": site,
            "label": label,
            "secs_since_prowlarr_start": self.secs(),
            "secs_since_restart": self.restarted.map(|t| t.elapsed().as_secs()),
            "answer_status": r.status,
            "answer_retry_after": r.header("Retry-After"),
            "answer_body": scrub_key(&r.body, &self.key).chars().take(600).collect::<String>(),
            "upstream_between": between,
            "upstream": up,
            "status": status,
            "backoff_s": backoff,
        }));
    }

    fn statuses(&self) -> Value {
        let all = api(&self.key, "GET", "/api/v1/indexerstatus", None).json();
        let mut out = serde_json::Map::new();
        for (n, site) in SITES.iter().enumerate() {
            let s =
                all.as_array().and_then(|a| a.iter().find(|s| s["indexerId"].as_u64() == Some(self.ids[n])).cloned());
            out.insert(site.to_string(), s.unwrap_or(Value::Null));
        }
        Value::Object(out)
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/test"));
    std::fs::create_dir_all(&dir).expect("golden dir");

    let caps = "tzcaps-all.xml";
    let ok_site = fixed_mock(caps, None, &answer(200, RSS, &page("tz-small.xml")));
    let mut refusing = answer(429, "text/plain", "slow down");
    refusing["headers"] = json!([["Retry-After", "3600"]]);
    let failing = [refusing, answer(500, "text/plain", "broken"), answer(500, "text/plain", "broken")];
    for site in SITES {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&ok_site.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    }

    let data = rig::run_dir().join("prowlarr-restart");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    let started = Instant::now();
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();

    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut ids = Vec::new();
    for (n, site) in SITES.iter().enumerate() {
        let item = crate::compare_newznab::generic_item(&schema, "Torznab", site, &site_url(n), None, None);
        let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site} failed: {} {:.600}", r.status, r.body);
        ids.push(r.json()["id"].as_u64().expect("id"));
    }
    for (n, feed) in failing.iter().enumerate() {
        let cfg = fixed_mock(caps, None, feed);
        let r = mock("PUT", &format!("/__mock/sites/{}", SITES[n]), Some(&cfg.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site change: {}", r.body);
    }

    let mut run = Run { key, started, restarted: None, ids, since: vec![0; SITES.len()], steps: Vec::new() };
    for n in 0..SITES.len() {
        run.since[n] = upstream(SITES[n], 0).0;
    }
    run.search(0, "429 at the start");
    run.search(1, "fail at the start");
    run.wait_until(16 * 60);
    run.search(1, "fail past the window");
    run.search(2, "fail past the window");
    run.wait_backoff(2);
    run.search(2, "fail again");
    run.search(3, "control before the stop");

    let before = run.statuses();
    let stopped_at = run.secs();
    println!("[{stopped_at:>5} s] stopping Prowlarr");
    drop(prowlarr);
    let prowlarr = rig::start_prowlarr_at(&data);
    run.restarted = Some(Instant::now());
    println!("[{:>5} s] Prowlarr is up again after {:?}", run.secs(), prowlarr.ready_after);
    assert_eq!(prowlarr.key, run.key, "the API key changed across the restart");
    let after = run.statuses();
    run.search(0, "at once after the restart");
    run.search(1, "at once after the restart");
    run.search(3, "control at once after the restart");
    // Prowlarr may have forgotten the back-off; then the one it gave before the stop is waited out.
    if after["restartc"].is_null() {
        let till = before["restartc"]["disabledTill"].as_str().and_then(unix).unwrap_or(0);
        let now = dredgr_server::indexer::unix_now();
        std::thread::sleep(Duration::from_secs((till + 3 - now).max(0) as u64));
    } else {
        run.wait_backoff(2);
    }
    run.search(2, "fail after the restart, its back-off over");
    let after_all = run.statuses();
    drop(prowlarr);

    let doc = json!({
        "prowlarr": version,
        "caps_page": caps,
        "ids": SITES.iter().zip(&run.ids).map(|(s, id)| (s.to_string(), json!(id))).collect::<serde_json::Map<_, _>>(),
        "stopped_at_secs": stopped_at,
        "status_before_stop": before,
        "status_after_restart": after,
        "status_at_end": after_all,
        "steps": run.steps,
    });
    std::fs::write(dir.join("restart.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.join("restart.json").display());
    true
}

/// A replay of `restart.json` through dredgr's indexers and store, on the recorded times
/// before the stop each back-off as long as Prowlarr's; then a clean stop, a new start
/// on the same store; after it every status as before the stop, the sites Prowlarr did not ask
/// in back-off (with the time left that Prowlarr's `Retry-After` gave), and the failure after
/// the restart backing off as long as Prowlarr's (the step kept, the new start's window applied).
#[cfg(test)]
mod replay {
    use std::collections::HashMap;
    use std::sync::Arc;

    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::{Failure, Indexer, UnixMs, start_grace};
    use dredgr_server::store::{Saver, Store, indexers::sync_file, status};
    use serde_json::Value;

    use crate::rig;

    /// Where the simulated Prowlarr first started, in unix seconds (as the ladder replay's).
    const START: i64 = 1_000_000;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/test/restart.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xtask compare restart`", path.display())),
        )
        .expect("json")
    }

    fn cfg(id: u32, site: &str) -> IndexerConfig {
        IndexerConfig {
            id,
            name: site.into(),
            definition: None,
            torznab: Some(Default::default()),
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn grace_at(secs: i64) {
        start_grace(std::time::UNIX_EPOCH + std::time::Duration::from_secs((START + secs) as u64));
    }

    /// A start as `main` does it: the store opened, the indexers synced, their statuses loaded.
    async fn start(dir: &std::path::Path, ids: &HashMap<String, u32>) -> (Store, Arc<Saver>, HashMap<String, Indexer>) {
        let store = Store::open(dir).expect("open");
        let file: Vec<IndexerConfig> = ids.iter().map(|(site, &id)| cfg(id, site)).collect();
        let (stored, mut statuses) = store
            .call(move |c| {
                let (stored, _) = sync_file(c, &file).expect("sync");
                Ok((stored, status::load(c)?))
            })
            .await
            .expect("store");
        let saver = Saver::new(store.clone());
        let indexers = stored
            .into_iter()
            .map(|c| (c.name.clone(), Indexer::new(c.clone()).saving(&saver, None, statuses.remove(&c.id), None)))
            .collect();
        (store, saver, indexers)
    }

    fn failure(site: &str) -> Failure {
        let upstream_429 = (site == "restarta").then_some(Some(3600));
        Failure {
            message: format!("{site} failed"),
            upstream_429,
            unsupported: false,
            local: false,
            status: None,
            no_backoff: false,
            login_rejected: false,
        }
    }

    #[test]
    fn the_backoff_survives_a_restart_as_in_prowlarr() {
        let _grace = crate::compare_ladder::replay::GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(replay());
    }

    async fn replay() {
        let g = golden();
        let ids: HashMap<String, u32> = g["ids"]
            .as_object()
            .expect("ids")
            .iter()
            .map(|(s, id)| (s.clone(), id.as_u64().expect("id") as u32))
            .collect();
        let stopped = g["stopped_at_secs"].as_i64().expect("stop");
        let dir = std::env::temp_dir().join(format!("dredgr-replay-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        grace_at(0);
        let (store, saver, mut indexers) = start(&dir, &ids).await;
        let mut checked = (0, 0);
        let mut before = HashMap::new();
        for step in g["steps"].as_array().expect("steps") {
            let site = step["site"].as_str().expect("site");
            let label = step["label"].as_str().expect("label");
            let secs = step["secs_since_prowlarr_start"].as_i64().expect("secs");
            let t = START + secs;
            let asked = !step["upstream"].as_array().expect("upstream").is_empty();
            let failed = step["answer_status"] != 200;
            if let Some(since) = step["secs_since_restart"].as_i64().filter(|_| before.is_empty()) {
                before =
                    indexers.iter().map(|(s, ix)| (s.clone(), ix.status(UnixMs::from_s(START + stopped)))).collect();
                drop(indexers);
                saver.flush().await;
                store.close().await;
                grace_at(secs - since);
                let (store2, saver2, ix2) = start(&dir, &ids).await;
                for (s, ix) in &ix2 {
                    let kept = dredgr_server::indexer::Status { last_success: None, ..before[s].clone() };
                    assert_eq!(
                        ix.status(UnixMs::from_s(START + stopped)),
                        kept,
                        "{s}: the status after the restart, all but the last success (kept in memory only)"
                    );
                }
                indexers = ix2;
                drop((store2, saver2));
            }
            let ix = &indexers[site];
            if !asked {
                // Prowlarr refused it unsent with the back-off's time left.
                let left = ix.disabled(UnixMs::from_s(t)).map(|(left, _)| left as i64);
                let theirs: i64 =
                    step["answer_retry_after"].as_str().and_then(|s| s.parse().ok()).expect("Retry-After");
                assert!(
                    left.is_some_and(|l| (l - theirs).abs() <= 4),
                    "{site} {label}: in back-off for {left:?}, Prowlarr's Retry-After {theirs}"
                );
                checked.0 += 1;
                continue;
            }
            assert_eq!(
                ix.disabled(UnixMs::from_s(t)),
                None,
                "{site} {label}: Prowlarr asked the site, so no back-off holds"
            );
            if failed {
                ix.record(&Err(failure(site)), UnixMs::from_s(t));
            } else {
                ix.record(&Ok(Default::default()), UnixMs::from_s(t));
            }
            let ours = ix.disabled(UnixMs::from_s(t)).map(|(left, _)| left as i64);
            assert_eq!(
                ours,
                step["backoff_s"].as_i64(),
                "{site} {label}: the back-off in seconds, dredgr's then Prowlarr's"
            );
            checked.1 += 1;
        }
        assert!(
            !before.is_empty() && checked.0 >= 2 && checked.1 >= 6,
            "the recording has a restart, unsent and sent steps: {checked:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
