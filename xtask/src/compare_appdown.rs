//! `cargo xt compare appdown`: what the pinned Prowlarr does when an app it syncs is
//! down, its scheduled tasks, and its "test all" of the apps, recorded as golden data for
//! dredgr's.
//!
//! Prowlarr runs on the stepped clock with Generic Torznab indexers on mock
//! sites, real Sonarr 4 and Radarr 7 behind the sync recording's logging proxy
//! (`compare_sync::Proxy`). The proxy in front of Sonarr can play the app down: it reads each
//! request, records it (status 0) and closes the connection without an answer, so every attempt
//! Prowlarr makes is seen.
//! Steps: both apps up, test all; Sonarr down, test all; indexer changes while it is down, at
//! once and after clock steps inside and past Prowlarr's first 15 minutes (are changes synced to
//! an app in back-off? how long is its back-off?); a full sync and the tests during the back-off;
//! Sonarr up again during and past the back-off (what does the next sync catch up?); down for
//! more than 6 hours (the health messages); up again; and the scheduled sync, run by Prowlarr's
//! own scheduler once the clock passes its next time (is it a full sync?).
//!
//! After each step (settled as in `compare_sync`): the requests Prowlarr sent the apps, the
//! health messages as they are and after a `CheckHealth` command, and each app's entries when
//! they changed. Also recorded: Prowlarr's task list (names and intervals). Written to
//! `verify/golden/<prowlarr>/sync/appdown-<mode>.json`, keys scrubbed as in `compare_sync`. Nothing
//! leaves loopback; the run happens inside the rig namespace.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::api;
use crate::baseline::set_site;
use crate::compare_ladder::unix;
use crate::compare_sync::{
    CLOSED, Down, ERROR, Log, PROWLARR_URL, Proxy, REFUSED, UP, Version, entry, generic_sites, layout, mock_site,
    set_field, settle, site_url,
};
use crate::rig;

/// The generic sites used, by their place in `generic_sites`: Prowlarr's indexers 1 (synctv),
/// 2 (syncmovies), 3 (syncall, added while Sonarr is down).
const SITES: [usize; 3] = [0, 1, 4];

/// How long the scheduled sync may take to start once the clock is past its time (Prowlarr's
/// scheduler checks on a real-time timer).
const SCHEDULE_LIMIT: Duration = Duration::from_secs(180);

struct Run {
    key: String,
    base: String,
    clock: rig::Clock,
    /// Prowlarr's clock, unix seconds, when it first answered.
    start: i64,
    sonarr: rig::Arr,
    radarr: rig::Arr,
    log: Log,
    down: Down,
    /// How Sonarr is down: its name and the proxy's mode.
    mode: (&'static str, u8),
    steps: Vec<Value>,
    last: [Value; 2],
    /// Prowlarr's indexer schema.
    schema: Vec<Value>,
}

impl Run {
    fn prowlarr(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let r = api(&self.base, &self.key, method, path, body.map(Value::to_string).as_deref());
        (
            r.status,
            serde_json::from_str(&r.body).unwrap_or_else(|_| json!(r.body.chars().take(1500).collect::<String>())),
        )
    }

    /// Seconds since Prowlarr started, on its clock.
    fn t(&self) -> i64 {
        self.clock.now() - self.start
    }

    fn entries(&self, app: &rig::Arr) -> Value {
        let list = api(&app.url(""), &app.key, "GET", "/api/v3/indexer", None).json();
        Value::Array(list.as_array().expect("indexer list").iter().map(entry).collect())
    }

    fn health(&self) -> Vec<Value> {
        let (_, h) = self.prowlarr("GET", "/api/v1/health", None);
        h.as_array()
            .map(|a| {
                a.iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect()
            })
            .unwrap_or_default()
    }

    /// An action through Prowlarr's API, recorded with its status and the answer's gist.
    fn act(&self, actions: &mut Vec<Value>, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, answer) = self.prowlarr(method, path, body.as_ref());
        eprintln!("  {method} {path} -> {status}");
        let kept = match &answer {
            Value::Object(o) if o.contains_key("implementation") => json!({"id": o.get("id"), "name": o.get("name")}),
            Value::Object(o) if o.contains_key("message") => json!({"message": o["message"]}),
            Value::Array(a) if a.iter().all(|v| v.get("isValid").is_some()) => Value::Array(
                a.iter().map(|v| json!({"id": v["id"], "isValid": v["isValid"], "validationFailures": v["validationFailures"].as_array().map(|f| f.iter().map(|f| json!({"propertyName": f["propertyName"], "errorMessage": f["errorMessage"], "isWarning": f["isWarning"]})).collect::<Vec<_>>())})).collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(|v| json!({"propertyName": v["propertyName"], "errorMessage": v["errorMessage"], "isWarning": v["isWarning"]})).collect()),
            Value::Object(o) if o.contains_key("commandName") || o.contains_key("name") => json!({"name": o.get("name"), "status": o.get("status")}),
            other => other.clone(),
        };
        actions.push(json!({"method": method, "path": path, "status": status, "answer": kept}));
        answer
    }

    fn add_indexer(&self, actions: &mut Vec<Value>, n: usize) -> u64 {
        let g = &generic_sites()[n];
        let item = crate::compare_newznab::generic_item(
            &self.schema,
            g.implementation,
            g.name,
            &site_url(n, g.name),
            None,
            None,
        );
        let a = self.act(actions, "POST", "/api/v1/indexer?forceSave=true", Some(item));
        a["id"].as_u64().unwrap_or_else(|| panic!("adding {}: {a}", g.name))
    }

    fn rename_indexer(&self, actions: &mut Vec<Value>, id: u64, name: &str) {
        let (status, mut item) = self.prowlarr("GET", &format!("/api/v1/indexer/{id}"), None);
        assert_eq!(status, 200, "indexer {id}: {item}");
        item["name"] = json!(name);
        let a = self.act(actions, "PUT", &format!("/api/v1/indexer/{id}?forceSave=true"), Some(item));
        assert_eq!(a["id"].as_u64(), Some(id), "renaming indexer {id}: {a}");
    }

    fn command(&self, actions: &mut Vec<Value>, name: &str) {
        self.act(actions, "POST", "/api/v1/command", Some(json!({"name": name})));
    }

    /// Sonarr down (as `self.mode` plays it) or up.
    fn set_down(&self, down: bool) {
        self.down.store(if down { self.mode.1 } else { UP }, Ordering::SeqCst);
        if !down {
            let since = Instant::now();
            while std::net::TcpStream::connect(("127.0.0.1", 18989)).is_err() {
                assert!(since.elapsed() < Duration::from_secs(10), "Sonarr's proxy does not listen again");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        eprintln!("  Sonarr {}", if down { self.mode.0 } else { "up" });
    }

    /// Sonarr's own test (its edit form's Test button in Prowlarr); its time on Prowlarr's clock.
    fn test_sonarr(&self, actions: &mut Vec<Value>) -> i64 {
        let (_, item) = self.prowlarr("GET", "/api/v1/applications/1", None);
        self.act(actions, "POST", "/api/v1/applications/test", Some(item));
        self.t()
    }

    /// Move Prowlarr's clock to `t` seconds after its start.
    fn at(&self, t: i64) {
        self.clock.advance_to(self.start + t);
    }

    /// One step: `act`, settle, then record what was sent, the health (as it is, then after a
    /// `CheckHealth` command, with what that sent), and the apps' entries when they changed.
    fn step(&mut self, label: &str, act: impl FnOnce(&mut Run, &mut Vec<Value>)) {
        let from = self.log.lock().expect("log").len();
        let mut actions = Vec::new();
        act(self, &mut actions);
        let t = self.t();
        let settled = settle(&self.key, &self.log);
        let sent: Vec<Value> = self.log.lock().expect("log")[from..].to_vec();
        let health = self.health();
        let mark = self.log.lock().expect("log").len();
        self.prowlarr("POST", "/api/v1/command", Some(&json!({"name": "CheckHealth"})));
        settle(&self.key, &self.log);
        let by_check: Vec<Value> = self.log.lock().expect("log")[mark..].to_vec();
        let checked = self.health();
        let (sonarr, radarr) = (self.entries(&self.sonarr), self.entries(&self.radarr));
        let line = |s: &Value| {
            format!(
                "{} {} {} -> {}",
                s["app"].as_str().unwrap_or(""),
                s["method"].as_str().unwrap_or(""),
                s["path"].as_str().unwrap_or(""),
                s["status"]
            )
        };
        eprintln!(
            "{label} (t {t} s): {} request(s) to the apps ({})\n  health: {}\n  checked: {}",
            sent.len(),
            sent.iter().map(line).collect::<Vec<_>>().join("; "),
            health.iter().map(|h| h["message"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" | "),
            checked.iter().map(|h| h["message"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" | "),
        );
        let mut changed = |n: usize, now: Value| -> Value {
            if now == self.last[n] {
                json!("unchanged")
            } else {
                self.last[n] = now.clone();
                now
            }
        };
        let (sonarr, radarr) = (changed(0, sonarr), changed(1, radarr));
        let down = self.down.load(Ordering::SeqCst) != UP;
        self.steps.push(json!({"step": label, "t_s": t, "sonarr_down": down, "actions": actions, "settled_ms": settled.as_millis() as u64, "sent_to_apps": sent, "health": health, "sent_by_health_check": by_check, "health_checked": checked, "sonarr": sonarr, "radarr": radarr}));
    }
}

/// Prowlarr's task list as recorded: name, task name, interval (minutes).
fn tasks(run: &Run) -> Vec<Value> {
    let (_, t) = run.prowlarr("GET", "/api/v1/system/task", None);
    t.as_array()
        .map(|a| {
            a.iter().map(|t| json!({"name": t["name"], "taskName": t["taskName"], "interval": t["interval"]})).collect()
        })
        .unwrap_or_default()
}

/// The `ApplicationIndexerSync` task's last and next execution (unix seconds on Prowlarr's
/// clock).
fn sync_task(run: &Run) -> (Option<i64>, Option<i64>) {
    let (_, t) = run.prowlarr("GET", "/api/v1/system/task", None);
    let task = t
        .as_array()
        .and_then(|a| a.iter().find(|t| t["taskName"] == "ApplicationIndexerSync"))
        .cloned()
        .unwrap_or(Value::Null);
    let time = |k: &str| task[k].as_str().and_then(|s| unix(&strip_fraction(s)));
    (time("lastExecution"), time("nextExecution"))
}

/// `2026-11-16T17:01:02.1234567Z` as `2026-11-16T17:01:02Z` (`unix` takes either, but not every
/// offset form Prowlarr may write: a `+00:00` ending becomes `Z`).
fn strip_fraction(s: &str) -> String {
    let s = s.strip_suffix("+00:00").map_or_else(|| s.to_string(), |s| format!("{s}Z"));
    match (s.find('.'), s.ends_with('Z')) {
        (Some(dot), true) => format!("{}Z", &s[..dot]),
        _ => s,
    }
}

/// The ways Sonarr is down: the word on the command line and the golden's name, the proxy's
/// mode, and what the golden says of it.
const MODES: [(&str, u8, &str); 3] = [
    (
        "closed",
        CLOSED,
        "Sonarr's proxy reads each request, records it with status 0 and closes the connection without an answer",
    ),
    ("refused", REFUSED, "nothing listens on Sonarr's address: connections are refused (no attempt is recorded)"),
    ("error", ERROR, "Sonarr's proxy answers each request 503 (Service Unavailable), recorded"),
];

pub fn run() -> bool {
    rig::ensure_contained();
    let word = std::env::args().nth(3).unwrap_or_else(|| "closed".into());
    let Some(&(mode_name, mode, mode_text)) = MODES.iter().find(|m| m.0 == word) else {
        eprintln!("compare appdown: unknown word {word:?} (closed, refused, error)");
        return false;
    };
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/sync"));
    let generic = generic_sites();
    for &n in &SITES {
        set_site(generic[n].name, mock_site(&generic[n]));
    }
    let data = rig::run_dir().join("appdown/prowlarr");
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("Prowlarr's data directory");
    let clock = rig::Clock::new(&data);
    let real_start = Instant::now();
    let prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    let start = clock.now() - real_start.elapsed().as_secs() as i64;
    eprintln!("Prowlarr {} is up on the stepped clock; Sonarr down means {mode_name}", prowlarr.version);
    let key = prowlarr.key.clone();
    let base = rig::prowlarr_url("");
    let schema =
        api(&base, &key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let app_schema = api(&base, &key, "GET", "/api/v1/applications/schema", None).json();

    let log: Log = Arc::default();
    let down: Down = Down::default();
    Proxy::start_full("sonarr", 18989, 8989, Arc::clone(&log), Version::default(), Arc::clone(&down));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let sonarr = rig::start_arr("sonarr", &rig::run_dir().join("appdown/sonarr"), true);
    let radarr = rig::start_arr("radarr", &rig::run_dir().join("appdown/radarr"), true);
    eprintln!("Sonarr {} and Radarr {} are up", sonarr.version, radarr.version);
    let mut run = Run {
        key: key.clone(),
        base,
        clock,
        start,
        sonarr,
        radarr,
        log,
        down,
        mode: (mode_name, mode),
        steps: Vec::new(),
        last: [Value::Null, Value::Null],
        schema,
    };
    let task_list = tasks(&run);
    // Whether Prowlarr shows an app's status the way it shows an indexer's (`/indexerstatus`).
    let (status_probe, _) = run.prowlarr("GET", "/api/v1/applicationstatus", None);

    let app_item = |implementation: &str, port: u16, app_key: &str| -> Value {
        let mut item = app_schema
            .as_array()
            .and_then(|a| a.iter().find(|i| i["implementation"] == implementation))
            .expect("app in Prowlarr's schema")
            .clone();
        item["name"] = json!(implementation);
        item["syncLevel"] = json!("fullSync");
        set_field(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut item, "baseUrl", json!(format!("http://127.0.0.1:{port}")));
        set_field(&mut item, "apiKey", json!(app_key));
        item
    };
    let (sonarr_key, radarr_key) = (run.sonarr.key.clone(), run.radarr.key.clone());

    run.step("indexers 1 and 2, Sonarr and Radarr added", |run, actions| {
        assert_eq!(run.add_indexer(actions, SITES[0]), 1);
        assert_eq!(run.add_indexer(actions, SITES[1]), 2);
        run.act(actions, "POST", "/api/v1/applications", Some(app_item("Sonarr", 18989, &sonarr_key)));
        run.act(actions, "POST", "/api/v1/applications", Some(app_item("Radarr", 17878, &radarr_key)));
    });
    run.step("test all, both apps up", |run, actions| {
        run.act(actions, "POST", "/api/v1/applications/testall", None);
    });
    run.step("Sonarr down: test all", |run, actions| {
        run.set_down(true);
        run.act(actions, "POST", "/api/v1/applications/testall", None);
    });
    let first_failure = run.t();
    run.step("Sonarr down: indexer 3 added", |run, actions| {
        assert_eq!(run.add_indexer(actions, SITES[2]), 3);
    });
    run.step("Sonarr down, at once: indexer 3 renamed", |run, actions| run.rename_indexer(actions, 3, "syncall b"));
    run.step("Sonarr down, 70 s later: indexer 3 renamed", |run, actions| {
        run.at(run.t() + 70);
        run.rename_indexer(actions, 3, "syncall c");
    });
    // Past Prowlarr's first 15 minutes (its indexers' grace after start, 900 s from its start).
    run.step("Sonarr down, past 1000 s: a full sync", |run, actions| {
        run.at(1000);
        run.command(actions, "ApplicationIndexerSync");
    });
    // Whether a failed sync alone puts the app in back-off.
    run.step("Sonarr down, at once: indexer 3 renamed", |run, actions| run.rename_indexer(actions, 3, "syncall d"));
    run.step("Sonarr down, at once: test all", |run, actions| {
        run.act(actions, "POST", "/api/v1/applications/testall", None);
    });
    let mut tested = 0;
    run.step("Sonarr down, at once: Sonarr's own test", |run, actions| tested = run.test_sonarr(actions));
    run.step("Sonarr down, at once: indexer 1 renamed", |run, actions| run.rename_indexer(actions, 1, "synctv b"));
    run.step("Sonarr down, 70 s after its test: indexer 1 renamed", |run, actions| {
        run.at(tested + 70);
        run.rename_indexer(actions, 1, "synctv c");
    });
    run.step("Sonarr down, at once: Sonarr's own test again", |run, actions| tested = run.test_sonarr(actions));
    run.step("Sonarr down, 70 s after that test: indexer 1 renamed", |run, actions| {
        run.at(tested + 70);
        run.rename_indexer(actions, 1, "synctv d");
    });
    run.step("Sonarr down, 310 s after that test: indexer 1 renamed", |run, actions| {
        run.at(tested + 310);
        run.rename_indexer(actions, 1, "synctv e");
    });
    run.step("Sonarr down, at once: Sonarr's own test a third time", |run, actions| tested = run.test_sonarr(actions));
    run.step("Sonarr up, at once (in its back-off): indexer 2 renamed", |run, actions| {
        run.set_down(false);
        run.rename_indexer(actions, 2, "syncmovies b");
    });
    run.step("Sonarr up, at once: a full sync", |run, actions| run.command(actions, "ApplicationIndexerSync"));
    run.step("Sonarr up, at once: test all", |run, actions| {
        run.act(actions, "POST", "/api/v1/applications/testall", None);
    });
    run.step("Sonarr up, at once: indexer 1 renamed", |run, actions| run.rename_indexer(actions, 1, "synctv f"));
    run.step("Sonarr up, 3700 s after its last test: indexer 1 renamed", |run, actions| {
        run.at(tested + 3700);
        run.rename_indexer(actions, 1, "synctv g");
    });
    run.step("Sonarr up: a full sync", |run, actions| run.command(actions, "ApplicationIndexerSync"));
    let mut down_again = 0;
    run.step("Sonarr down again: a full sync, then Sonarr's own test", |run, actions| {
        run.set_down(true);
        run.command(actions, "ApplicationIndexerSync");
        settle(&run.key, &run.log);
        down_again = run.test_sonarr(actions);
    });
    run.step("Sonarr down, 3 h later: a full sync, then Sonarr's own test", |run, actions| {
        run.at(down_again + 3 * 3600);
        run.command(actions, "ApplicationIndexerSync");
        settle(&run.key, &run.log);
        run.test_sonarr(actions);
    });
    run.step("Sonarr down, 6 h 10 min after it went down again: a full sync, then its own test", |run, actions| {
        run.at(down_again + 6 * 3600 + 600);
        run.command(actions, "ApplicationIndexerSync");
        settle(&run.key, &run.log);
        run.test_sonarr(actions);
    });
    run.step("Sonarr up: test all", |run, actions| {
        run.set_down(false);
        run.act(actions, "POST", "/api/v1/applications/testall", None);
    });
    run.step("Sonarr up, at once: indexer 3 renamed", |run, actions| run.rename_indexer(actions, 3, "syncall e"));
    run.step("Sonarr up, 3700 s later: indexer 3 renamed", |run, actions| {
        run.at(run.t() + 3700);
        run.rename_indexer(actions, 3, "syncall f");
    });

    // The scheduled sync: an entry deleted by hand in Radarr (a full sync puts it back, a sync
    // of changed indexers does not), then the clock past the task's next time.
    let (last_before, next) = sync_task(&run);
    let mut fired = Value::Null;
    run.step("Radarr's entry for indexer 2 deleted in Radarr; the scheduled sync", |run, actions| {
        let list = api(&run.radarr.url(""), &run.radarr.key, "GET", "/api/v3/indexer", None).json();
        let target = format!("{PROWLARR_URL}/2/");
        let id = list.as_array().and_then(|l| l.iter().find(|e| e["fields"].as_array().is_some_and(|f| f.iter().any(|f| f["name"] == "baseUrl" && f["value"] == target.as_str())))).and_then(|e| e["id"].as_u64()).expect("Radarr's entry for indexer 2");
        let r = api(&run.radarr.url(""), &run.radarr.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
        actions.push(json!({"via": "radarr", "method": "DELETE", "path": format!("/api/v3/indexer/{id}"), "status": r.status}));
        let due = next.expect("the sync task's next execution");
        run.clock.advance_to(due + 5);
        let waited = Instant::now();
        loop {
            let (last, _) = sync_task(run);
            if last != last_before {
                fired = json!({"ran": true, "after_real_s": waited.elapsed().as_secs(), "last_before_t_s": last_before.map(|l| l - run.start), "due_t_s": due - run.start, "last_t_s": last.map(|l| l - run.start)});
                break;
            }
            if waited.elapsed() > SCHEDULE_LIMIT {
                fired = json!({"ran": false, "waited_real_s": waited.elapsed().as_secs(), "due_t_s": due - run.start});
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        eprintln!("  the scheduled sync: {fired}");
    });

    let sites: Vec<Value> = SITES.iter().enumerate().map(|(i, &n)| json!({"prowlarr_id": i + 1, "name": generic[n].name, "kind": generic[n].implementation, "url": site_url(n, generic[n].name)})).collect();
    let doc = json!({
        "prowlarr": version,
        "sonarr": run.sonarr.version,
        "radarr": run.radarr.version,
        "prowlarr_url": PROWLARR_URL,
        "down": mode_name,
        "down_means": mode_text,
        "clock": "stepped; t_s: seconds after Prowlarr's start on its clock",
        "first_failure_t_s": first_failure,
        "tasks": task_list,
        "applicationstatus_probe": status_probe,
        "scheduled_sync": fired,
        "sites": sites,
        "steps": run.steps,
        "clock_offset_s": run.clock.offset(),
    });
    let mut text = String::new();
    layout(&doc, 0, &mut text);
    let text = text
        .replace(&key, "{PROWLARR_KEY}")
        .replace(&run.sonarr.key, "{SONARR_KEY}")
        .replace(&run.radarr.key, "{RADARR_KEY}");
    std::fs::create_dir_all(&dir).expect("golden dir");
    std::fs::write(dir.join(format!("appdown-{mode_name}.json")), text + "\n").expect("write golden");
    eprintln!(
        "\nwritten to {} (real time {} s)",
        dir.join(format!("appdown-{mode_name}.json")).display(),
        real_start.elapsed().as_secs()
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prowlarrs_times_are_read_with_or_without_fractions() {
        assert_eq!(strip_fraction("2026-11-16T17:01:02.1234567Z"), "2026-11-16T17:01:02Z");
        assert_eq!(strip_fraction("2026-11-16T17:01:02Z"), "2026-11-16T17:01:02Z");
        assert_eq!(strip_fraction("2026-11-16T17:01:02+00:00"), "2026-11-16T17:01:02Z");
        assert_eq!(unix(&strip_fraction("1970-01-02T00:00:01.5Z")), Some(86_401));
    }

    /// Each mode's golden: keys scrubbed, every step recorded with the time on Prowlarr's clock
    /// growing, the scheduled sync run.
    #[test]
    fn the_goldens_are_scrubbed_and_complete() {
        let version = rig::pin("PROWLARR_VERSION");
        for (mode, _, _) in MODES {
            let path = rig::root().join(format!("verify/golden/prowlarr-{version}/sync/appdown-{mode}.json"));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare appdown {mode}`", path.display()));
            let hex_run = text.as_bytes().split(|b| !b.is_ascii_hexdigit()).map(<[u8]>::len).max().unwrap_or(0);
            assert!(hex_run < 32, "{mode}: a {hex_run}-digit hex run in the golden: an API key left in?");
            let doc: Value = serde_json::from_str(&text).expect("json");
            assert_eq!((doc["prowlarr"].as_str(), doc["down"].as_str()), (Some(version.as_str()), Some(mode)));
            let steps = doc["steps"].as_array().expect("steps");
            assert!(steps.len() >= 25, "{mode}: {} steps", steps.len());
            let times: Vec<i64> = steps.iter().map(|s| s["t_s"].as_i64().expect("t_s")).collect();
            assert!(times.windows(2).all(|w| w[0] <= w[1]), "{mode}: the clock went back: {times:?}");
            assert_eq!(doc["scheduled_sync"]["ran"], true, "{mode}");
        }
    }
}
