//! `cargo xt compare vip` (stepped clock): the pinned Prowlarr's VIP expiry: which indexer
//! kinds carry `vipExpiration` (its schema), which values an add takes (refused, a warning,
//! saved as written), and its health issues for dates around today and a week ahead: with every
//! value (one its checks cannot read breaks them), after deleting those one by one, then at
//! points of its stepped clock (half past noon, the last minute of the day, the first of the
//! next, its noon, a week later).
//!
//! Written to `verify/golden/<prowlarr>/vip/vip.json`, each date as an offset in days from the
//! recording's first day (`{D+7}`), so the replay can put it on any day. Nothing leaves
//! loopback; the run happens inside the rig namespace (every indexer is a Generic Torznab or
//! Newznab site of the mock). Replayed by `dredgr_server` `native::tests::vip_checks_as_prowlarr`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, local_offset};
use crate::compare_sync::set_field;
use crate::rig;

const SETTLE: Duration = Duration::from_millis(2300);
/// Longer than Prowlarr's wait before it runs the checks an event calls.
const DEBOUNCE: Duration = Duration::from_secs(8);

/// The golden, which also stores the scenario a recording reads back (`--scenario <file>`
/// records from `<file>`): the mock `sites` (configurations as [`crate::scenario::put_site`]
/// reads them); `kinds`, each indexer kind's `site` and optional `api_key`; `adds`, in order,
/// `[kind, name, value]`, where `{D+n}` in a value is the local date n days after the
/// recording's first day, `{D+n}T...` a time on it (Prowlarr validates its Generic Newznab
/// settings, its Torznab ones not, observed); `deletes`, the indexers deleted one by one at the
/// first check's time; `checks`, `[label, day, local seconds]` after those.
const GOLDEN: &str = "vip/vip.json";

/// Civil date (year, month, day) of a count of days since 1970-01-01 (Howard Hinnant's).
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A value with its placeholders (`{D+n}`, `{M/D/Y+n}`, `{D.M.Y+n}`) put on the day `day0` (days since 1970).
pub fn expand(value: &str, day0: i64) -> String {
    let mut out = value.to_string();
    for n in -1..=30 {
        let (y, m, d) = civil(day0 + n);
        out = out.replace(&format!("{{D{n:+}}}"), &format!("{y:04}-{m:02}-{d:02}"));
        out = out.replace(&format!("{{M/D/Y{n:+}}}"), &format!("{m:02}/{d:02}/{y:04}"));
        out = out.replace(&format!("{{D.M.Y{n:+}}}"), &format!("{d:02}.{m:02}.{y:04}"));
    }
    out
}

/// Undoes [`expand`] in Prowlarr's answers: each date of the days around `day0` back to its
/// placeholder.
pub(crate) fn placeholders(text: &str, day0: i64) -> String {
    let mut out = text.to_string();
    for n in (-1..=30).rev() {
        let (y, m, d) = civil(day0 + n);
        out = out.replace(&format!("{y:04}-{m:02}-{d:02}"), &format!("{{D{n:+}}}"));
        out = out.replace(&format!("{m:02}/{d:02}/{y:04}"), &format!("{{M/D/Y{n:+}}}"));
        out = out.replace(&format!("{d:02}.{m:02}.{y:04}"), &format!("{{D.M.Y{n:+}}}"));
    }
    out
}

pub fn run() -> bool {
    let Some(scenario) = crate::scenario::stored("vip", GOLDEN) else { return false };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/vip"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for site in scenario["sites"].as_object().expect("sites").keys() {
        crate::scenario::put_site(&scenario, site, site);
    }

    let data = rig::run_dir().join("prowlarr-vip");
    let _ = std::fs::remove_dir_all(&data);
    let clock = rig::Clock::new(&data);
    let _prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    let key = _prowlarr.key.clone();
    eprintln!("Prowlarr {} is up on the stepped clock", _prowlarr.version);

    let now = clock.now();
    let offset = local_offset(now);
    let half_past_noon = 12 * 3600 + 1800;
    let lead_s = 20 * 60;
    let mut day0 = (now + offset).div_euclid(86_400);
    while day0 * 86_400 + half_past_noon - offset < now + lead_s {
        day0 += 1;
    }
    let at = |day: i64, s: i64| (day0 + day) * 86_400 + s - local_offset((day0 + day) * 86_400 + s - offset);
    clock.advance_to(at(0, half_past_noon));

    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let with_vip: Vec<Value> = schema
        .iter()
        .filter_map(|s| {
            let f = s["fields"].as_array()?.iter().find(|f| f["name"] == "vipExpiration")?;
            Some(json!({"implementation": s["implementation"], "name": s["name"], "type": f["type"], "label": f["label"], "helpText": f["helpText"], "value": f["value"]}))
        })
        .collect();
    println!("schema: {} kinds with vipExpiration", with_vip.len());

    let mut adds = Vec::new();
    for add in scenario["adds"].as_array().expect("adds") {
        let [kind, label, value] = [0, 1, 2].map(|n| add[n].as_str().expect("[kind, name, value]"));
        let value = expand(value, day0);
        let of = &scenario["kinds"][kind];
        let url = format!("http://127.0.7.1:{}/site/{}", rig::MOCK_PORT, of["site"].as_str().expect("site"));
        let mut item = crate::compare_newznab::generic_item(&schema, kind, label, &url, of["api_key"].as_str(), None);
        set_field(&mut item, "vipExpiration", json!(value));
        let first = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        let kept_errors = |body: &Value| -> Value {
            body.as_array().map_or(Value::Null, |a| Value::Array(a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"], "isWarning": e["isWarning"]})).collect()))
        };
        let mut step = json!({"kind": kind, "name": label, "value": placeholders(&value, day0), "status": first.status, "errors": kept_errors(&first.json())});
        let saved = if first.status == 201 {
            Some(first.json())
        } else {
            let forced = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
            step["forced_status"] = json!(forced.status);
            step["forced_errors"] = kept_errors(&forced.json());
            (forced.status == 201).then(|| forced.json())
        };
        if let Some(s) = saved {
            let stored = s["fields"]
                .as_array()
                .and_then(|f| f.iter().find(|f| f["name"] == "vipExpiration"))
                .map_or(Value::Null, |f| f["value"].clone());
            step["id"] = s["id"].clone();
            step["stored"] = json!(stored.as_str().map(|v| placeholders(v, day0)));
        }
        println!("add {label} ({value}): {step}");
        adds.push(step);
        std::thread::sleep(SETTLE);
    }

    let mut checks = Vec::new();
    // Prowlarr's VIP checks at least at `t` on its clock. They run on an indexer's add, change
    // or delete, a few seconds later (debounced), with the other checks those events call;
    // a `CheckHealth` command would run them with every check, of which some throw without a
    // network (the time and update checks), and an exception in one drops the results of all.
    // So the first indexer is saved again as it is.
    let mut health = |label: &str, t: i64| {
        clock.advance_to(t);
        let first = api(&key, "GET", "/api/v1/indexer/1", None).json();
        let r = api(&key, "PUT", "/api/v1/indexer/1?forceSave=true", Some(&first.to_string()));
        assert!(r.status < 300, "saving the first indexer again: {} {:.300}", r.status, r.body);
        std::thread::sleep(DEBOUNCE);
        let issues: Vec<Value> = api(&key, "GET", "/api/v1/health", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|h| h["source"].as_str().is_some_and(|s| s.starts_with("IndexerVIP")))
            .map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"].as_str().map(|m| placeholders(m, day0))}))
            .collect();
        let late = clock.now() - t;
        println!("--- {label} (+{late} s late): {issues:?}");
        checks.push(json!({"step": label, "day": (t + local_offset(t)).div_euclid(86_400) - day0, "local_s": (t + local_offset(t)).rem_euclid(86_400), "health": issues}));
    };
    let noon = at(0, half_past_noon);
    // A value its checks cannot read throws in both, for every indexer: the answer
    // stays as the last run that worked.
    health("every value", noon);
    let mut deleted = Vec::new();
    for name in scenario["deletes"].as_array().expect("deletes").iter().filter_map(Value::as_str) {
        let Some(id) = adds.iter().find(|a| a["name"] == name).and_then(|a| a["id"].as_u64()) else { continue };
        let r = api(&key, "DELETE", &format!("/api/v1/indexer/{id}"), None);
        assert!(r.status < 300, "deleting {name}: {} {:.300}", r.status, r.body);
        deleted.push(name);
        health(&format!("{name} deleted"), noon);
    }
    for check in scenario["checks"].as_array().expect("checks") {
        health(check[0].as_str().expect("label"), at(check[1].as_i64().expect("day"), check[2].as_i64().expect("s")));
    }

    let kinds = &scenario["kinds"];
    let doc = json!({"prowlarr": version, "site": kinds["Torznab"]["site"], "newznab_site": kinds["Newznab"]["site"], "utc_offset_s": offset, "schema": with_vip, "adds": adds, "deleted": deleted, "health": checks, "scenario": scenario});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("vip.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}
