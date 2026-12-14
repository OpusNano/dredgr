//! Lookups in a native tracker's golden for the facts its tests check beyond the replay.

use serde_json::Value;

use super::{Phase, Tracker, digest};
use crate::rig;

/// The tracker's golden of `phase`, from the pinned Prowlarr's folder.
///
/// # Panics
/// When the file is missing or not JSON, or its digest is not the one of the tracker's
/// current model and table (the golden must be recorded again).
pub(super) fn golden(t: &Tracker, phase: Phase) -> Value {
    let path = rig::root().join(format!(
        "verify/golden/prowlarr-{}/native/{}.json",
        rig::pin("PROWLARR_VERSION"),
        phase.stem(t)
    ));
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
    assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
    doc
}

/// # Panics
/// When the golden has no group named `g`.
pub(super) fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
    doc["groups"].as_array().expect("groups").iter().find(|x| x["name"] == g).unwrap_or_else(|| panic!("no group {g}"))
}

/// The first step of kind `kind` in group `g`, of case `case` when one is given.
///
/// # Panics
/// When there is no such step.
pub(super) fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
    group(doc, g)["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
        .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
}

/// Every step of kind `kind` in group `g`, in recorded order.
pub(super) fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
    group(doc, g)["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
}

/// An upstream request: its method and URI.
pub(super) type Ask = (String, String);

pub(super) fn upstream(s: &Value) -> Vec<Ask> {
    s["upstream"]
        .as_array()
        .map(|u| {
            u.iter()
                .map(|x| (x["method"].as_str().unwrap_or("").to_string(), x["uri"].as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Each upstream request as `METHOD URI`.
pub(super) fn requests(s: &Value) -> Vec<String> {
    s["upstream"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
        .collect()
}

/// Each upstream request as `METHOD URI STATUS`.
pub(super) fn asked(s: &Value) -> Vec<String> {
    s["upstream"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| format!("{} {} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"]))
        .collect()
}

/// The status each upstream request was answered with, which the replay does not compare.
pub(super) fn statuses(s: &Value) -> Vec<u64> {
    s["upstream"].as_array().map_or(&[][..], Vec::as_slice).iter().filter_map(|u| u["status"].as_u64()).collect()
}

/// The back-off in seconds of each clocked group's search, which the replay does not compare.
pub(super) fn backoffs(clock: &Value, want: &[(&str, i64)]) {
    for (g, backoff) in want {
        let s = step(clock, g, "search", Some("limited"));
        assert_eq!(s["indexer_status"]["backoff_s"].as_i64(), Some(*backoff), "{g}");
    }
}

pub(super) fn items(s: &Value) -> &[Value] {
    s["items"].as_array().map_or(&[], Vec::as_slice)
}
