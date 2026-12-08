//! Percentiles and the benchmark log.

use std::io::Write as _;

use serde::Serialize;

/// Nearest-rank percentile of an unsorted sample; `p` in (0, 100].
pub fn percentile(samples: &[f64], p: f64) -> f64 {
    assert!(!samples.is_empty(), "percentile of an empty sample");
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).expect("no NaN in samples"));
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[derive(Serialize, Clone)]
pub struct Row {
    pub date: String,
    pub commit: String,
    pub system: String,
    pub version: String,
    pub area: String,
    pub id: String,
    pub scenario: String,
    pub unit: String,
    pub n: usize,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub max: f64,
    /// Scenario-specific figures and notes (breakdowns, counts, checks).
    pub extra: serde_json::Value,
}

pub struct Run {
    pub date: String,
    pub commit: String,
    pub system: String,
    pub version: String,
    pub rows: Vec<Row>,
    /// When set, every row records the CPU that processes outside the rig used since the row
    /// before (`others_cpu_ms`, `others_cores`), and a busy machine is reported on the spot.
    pub load: Option<crate::rig::Load>,
    /// The figures of the last measured window, for rows that share it.
    pub last_others: (u64, f64),
    /// Which build of an A/B run (`cargo xtask ab`) the rows belong to, in the printed lines; empty
    /// otherwise.
    pub tag: String,
    /// The system's `host:port`: every row records what the measuring client asked of it since
    /// the row before (`work`: requests, answered, errors, bytes; `http::Work`), when it asked
    /// anything. A row measured on the same requests as the one before (D1w after D1) has none.
    pub client: Option<String>,
    pub last_work: crate::http::Work,
}

/// Other processes using more than this many cores on average make a row suspect.
pub const OTHERS_WARN_CORES: f64 = 0.1;

impl Run {
    /// Record a latency distribution.
    pub fn dist(
        &mut self,
        area: &str,
        id: &str,
        scenario: &str,
        unit: &str,
        samples: &[f64],
        mut extra: serde_json::Value,
    ) {
        if let Some(earlier) = self.load {
            let now = crate::rig::Load::now();
            // A row emitted right after another (D1w after D1) shares its window: the CPU ticks
            // are 10 ms, so a few milliseconds of wall time say nothing on their own.
            let fresh = now.wall_since(&earlier) >= std::time::Duration::from_millis(500);
            let (ms, cores) = if fresh { now.others_since(&earlier) } else { self.last_others };
            self.last_others = (ms, cores);
            if extra.is_null() {
                extra = serde_json::json!({});
            }
            if let Some(o) = extra.as_object_mut() {
                o.insert("others_cpu_ms".into(), ms.into());
                o.insert("others_cores".into(), ((cores * 100.0).round() / 100.0).into());
            }
            if cores > OTHERS_WARN_CORES {
                eprintln!(
                    "  !!   {id}: processes outside the rig used {cores:.2} cores on average while it was measured ({ms} ms of CPU); this row is suspect"
                );
            }
            if fresh {
                self.load = Some(crate::rig::Load::now());
            }
        }
        if let Some(authority) = &self.client {
            let now = crate::http::work_of(authority);
            let w = now.since(self.last_work);
            self.last_work = now;
            if w.requests > 0 {
                if extra.is_null() {
                    extra = serde_json::json!({});
                }
                if let Some(o) = extra.as_object_mut() {
                    o.insert("work".into(), serde_json::json!({"requests": w.requests, "answered": w.answered, "errors": w.errors, "bytes": w.bytes}));
                }
            }
        }
        let max = samples.iter().copied().fold(f64::MIN, f64::max);
        let row = Row {
            date: self.date.clone(),
            commit: self.commit.clone(),
            system: self.system.clone(),
            version: self.version.clone(),
            area: area.to_string(),
            id: id.to_string(),
            scenario: scenario.to_string(),
            unit: unit.to_string(),
            n: samples.len(),
            p50: percentile(samples, 50.0),
            p90: percentile(samples, 90.0),
            p99: percentile(samples, 99.0),
            max,
            extra,
        };
        eprintln!(
            "{:<2}{:<4} {:<58} n={:<5} p50={:<9.2} p90={:<9.2} p99={:<9.2} max={:<9.2} {}",
            self.tag, row.id, row.scenario, row.n, row.p50, row.p90, row.p99, row.max, row.unit
        );
        self.rows.push(row);
    }

    /// Record a single figure (a count, a size) in the same table.
    pub fn value(&mut self, area: &str, id: &str, scenario: &str, unit: &str, value: f64, extra: serde_json::Value) {
        self.dist(area, id, scenario, unit, &[value], extra);
    }

    /// Append the run to the bench log (`rig::bench_log`): one `{"run": ...}` line saying what the
    /// run was (date, system, version, commit, note), then one JSON object per row. Says where.
    pub fn append(&self, heading_note: &str) {
        let path = crate::rig::bench_log();
        std::fs::create_dir_all(crate::rig::bench_dir()).expect("bench dir");
        let mut jsonl = std::fs::OpenOptions::new().create(true).append(true).open(&path).expect("log.jsonl");
        let run = serde_json::json!({"run": {"date": self.date, "system": self.system, "version": self.version, "commit": self.commit, "note": heading_note}});
        writeln!(jsonl, "{}", scrub_api_keys(&run.to_string())).expect("write log.jsonl");
        for row in &self.rows {
            writeln!(jsonl, "{}", scrub_api_keys(&serde_json::to_string(row).expect("row"))).expect("write log.jsonl");
        }
        eprintln!("appended {} {} rows to {}", self.rows.len(), self.system, path.display());
    }
}

/// Every `apikey=` followed by 32 hex digits (a Prowlarr or *arr key, in a URL a row quotes, such
/// as a client error) with the key replaced: the log is pushed, and a key never belongs in it,
/// even a throwaway rig instance's (the pre-push check refuses them).
pub fn scrub_api_keys(text: &str) -> String {
    const MARK: &str = "apikey=";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let (head, tail) = rest.split_at(at + MARK.len());
        out.push_str(head);
        let key_len = tail.bytes().take_while(u8::is_ascii_hexdigit).count();
        if key_len == 32 {
            out.push_str("(key)");
            rest = &tail[32..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{percentile, scrub_api_keys};

    #[test]
    fn api_keys_scrubbed() {
        let k = "ac19a4e56b6e4e7790b4b196f128d01e";
        assert_eq!(
            scrub_api_keys(&format!("x/api?t=search&apikey={k}: timed out")),
            "x/api?t=search&apikey=(key): timed out"
        );
        assert_eq!(scrub_api_keys(&format!("apikey={k}&apikey={k}")), "apikey=(key)&apikey=(key)");
        assert_eq!(
            scrub_api_keys("apikey=benchkey0123456789abcdef"),
            "apikey=benchkey0123456789abcdef",
            "not a 32-digit hex key: kept"
        );
        assert_eq!(scrub_api_keys("apikey="), "apikey=");
    }

    #[test]
    fn nearest_rank() {
        let s: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&s, 50.0), 50.0);
        assert_eq!(percentile(&s, 90.0), 90.0);
        assert_eq!(percentile(&s, 99.0), 99.0);
        assert_eq!(percentile(&s, 100.0), 100.0);
        assert_eq!(percentile(&[7.0], 99.0), 7.0);
        assert_eq!(percentile(&[3.0, 1.0, 2.0], 50.0), 2.0);
    }
}
