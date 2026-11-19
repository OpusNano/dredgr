//! `cargo xt compare vip` (~4 min, stepped clock): the pinned Prowlarr's VIP expiry (FEATURES
//! V1.x, D-291): which indexer kinds carry `vipExpiration` (its schema), which values an add
//! takes (refused, a warning, saved as written), and its health issues for dates around today
//! and a week ahead: with every value (one its checks cannot read breaks them, D-291), after
//! deleting those one by one, then at points of its stepped clock (half past noon, the last
//! minute of the day, the first of the next, its noon, a week later).
//!
//! Written to `verify/golden/<prowlarr>/vip/vip.json`, each date as an offset in days from the
//! recording's first day (`{D+7}`), so the replay can put it on any day. Nothing leaves
//! loopback; the run happens inside the rig namespace (every indexer is a Generic Torznab or
//! Newznab site of the mock). Replayed by `dredgr_server` `native::tests::vip_checks_as_prowlarr`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, mock};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::compare_sync::set_field;
use crate::rig;

const SITE: &str = "tzvip";
const NZ_SITE: &str = "nzvip";
const NZ_KEY: &str = "dredgrfakekey";
const SETTLE: Duration = Duration::from_millis(2300);
/// Longer than Prowlarr's wait before it runs the checks an event calls.
const DEBOUNCE: Duration = Duration::from_secs(8);

/// The values added, by name: `{D+n}` is the local date n days after the recording's first day,
/// `{D+n}T...` a time on it. Each is a Generic Torznab indexer; those of [`NEWZNAB`] a Generic
/// Newznab one too, whose settings Prowlarr validates (its Torznab ones it does not, observed).
pub const VALUES: &[(&str, &str)] = &[
    ("none", ""),
    ("yesterday", "{D-1}"),
    ("today", "{D+0}"),
    ("tomorrow", "{D+1}"),
    ("in 6 days", "{D+6}"),
    ("in 7 days", "{D+7}"),
    ("in 8 days", "{D+8}"),
    ("in 30 days", "{D+30}"),
    ("in 7 days, 22:30 UTC", "{D+7}T22:30:00Z"),
    ("in 8 days, 01:00 local", "{D+8}T01:00:00"),
    ("slashes", "{M/D/Y+3}"),
    ("dots", "{D.M.Y+3}"),
    ("padded", " {D+3} "),
    ("words", "soon"),
];

/// The values also added to a Generic Newznab indexer.
pub const NEWZNAB: &[(&str, &str)] = &[("yesterday", "{D-1}"), ("in 3 days", "{D+3}"), ("slashes", "{M/D/Y+3}"), ("padded", " {D+3} "), ("words", "soon")];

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

/// A value of [`VALUES`] with its placeholders put on the day `day0` (days since 1970).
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

/// The machine's (and so Prowlarr's) offset from UTC at `t`, in seconds, through `date(1)`.
fn local_offset(t: i64) -> i64 {
    let out = std::process::Command::new("date").arg("-d").arg(format!("@{t}")).arg("+%z").output().expect("date");
    let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let sign = if z.starts_with('-') { -1 } else { 1 };
    let digits: i64 = z.trim_start_matches(['+', '-']).parse().unwrap_or(0);
    sign * ((digits / 100) * 3600 + (digits % 100) * 60)
}

/// Undoes [`expand`] in Prowlarr's answers: each date of the days around `day0` back to its
/// placeholder.
fn placeholders(text: &str, day0: i64) -> String {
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
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/vip"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let site = fixed_mock("tzcaps-all.xml", None, &answer(200, RSS, &page("tz-small.xml")));
    let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&site.to_string()));
    assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    let url = format!("http://127.0.7.1:{}/site/{SITE}", rig::MOCK_PORT);
    let nz = fixed_mock("nzcaps-main.xml", Some(NZ_KEY), &answer(200, RSS, &page("nz-items.xml")));
    let r = mock("PUT", &format!("/__mock/sites/{NZ_SITE}"), Some(&nz.to_string()));
    assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    let nz_url = format!("http://127.0.7.1:{}/site/{NZ_SITE}", rig::MOCK_PORT);

    let data = rig::run_dir().join("prowlarr-vip");
    let _ = std::fs::remove_dir_all(&data);
    let clock = rig::Clock::new(&data);
    let _prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    let key = _prowlarr.key.clone();
    eprintln!("Prowlarr {} is up on the stepped clock", _prowlarr.version);

    // Day 0 is the first local day whose half past noon is at least 20 minutes ahead.
    let now = clock.now();
    let offset = local_offset(now);
    let mut day0 = (now + offset).div_euclid(86_400);
    while day0 * 86_400 + 12 * 3600 + 1800 - offset < now + 20 * 60 {
        day0 += 1;
    }
    let at = |day: i64, s: i64| (day0 + day) * 86_400 + s - local_offset((day0 + day) * 86_400 + s - offset);
    clock.advance_to(at(0, 12 * 3600 + 1800));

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
    let cases = VALUES.iter().map(|v| ("Torznab", v)).chain(NEWZNAB.iter().map(|v| ("Newznab", v)));
    for (kind, (name, value)) in cases {
        let value = expand(value, day0);
        let label = if kind == "Torznab" { format!("vip {name}") } else { format!("nz {name}") };
        let mut item = if kind == "Torznab" {
            crate::compare_newznab::generic_item(&schema, "Torznab", &label, &url, None, None)
        } else {
            crate::compare_newznab::generic_item(&schema, "Newznab", &label, &nz_url, Some(NZ_KEY), None)
        };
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
            let stored = s["fields"].as_array().and_then(|f| f.iter().find(|f| f["name"] == "vipExpiration")).map_or(Value::Null, |f| f["value"].clone());
            step["id"] = s["id"].clone();
            step["stored"] = json!(stored.as_str().map(|v| placeholders(v, day0)));
        }
        println!("add {name} ({value}): {step}");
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
    let noon = at(0, 12 * 3600 + 1800);
    // A value its checks cannot read throws in both, for every indexer (D-291): the answer
    // stays as the last run that worked. Those indexers deleted one by one.
    health("every value", noon);
    let mut deleted = Vec::new();
    for name in ["vip words", "vip dots", "vip slashes", "nz slashes"] {
        let Some(id) = adds.iter().find(|a| a["name"] == name).and_then(|a| a["id"].as_u64()) else { continue };
        let r = api(&key, "DELETE", &format!("/api/v1/indexer/{id}"), None);
        assert!(r.status < 300, "deleting {name}: {} {:.300}", r.status, r.body);
        deleted.push(name);
        health(&format!("{name} deleted"), noon);
    }
    health("day 0, 23:59", at(0, 23 * 3600 + 59 * 60));
    health("day 1, 00:01", at(1, 60));
    health("day 1, 12:30", at(1, 12 * 3600 + 1800));
    health("day 7, 12:30", at(7, 12 * 3600 + 1800));
    health("day 8, 00:01", at(8, 60));

    let doc = json!({"prowlarr": version, "site": SITE, "newznab_site": NZ_SITE, "utc_offset_s": offset, "schema": with_vip, "adds": adds, "deleted": deleted, "health": checks});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("vip.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}
