//! `cargo xt compare limits`: what the pinned Prowlarr answers once an indexer's query limit or
//! grab limit is reached, which requests count, and when the window lets them through again.
//! Prowlarr runs on the stepped clock: the hours and days the windows take are clock steps.
//!
//! One Generic Torznab indexer (the site of `compare options`: `rig/pages/tz-magnets.xml`, torrent
//! files at `dl/<n>.torrent`) with a query limit of 3 and a grab limit of 2 an hour; the first
//! request at a local half hour (`T0`, 12:30), so a window counted per calendar hour or day reads
//! otherwise than one counted back from now. Steps: requests of every kind until both limits
//! are reached and at them (caps, searches, RSS, paging, both feed paths, the indexer's test, the
//! aggregate search, grabs of a file and of a magnet), health and status; a restart; the clock
//! stepped past the hour boundary and past the first query's hour; the unit made a day, stepped
//! past midnight and past the day; the limits lifted; which kinds of query count (a failed one,
//! RSS, tvsearch, paging, the Newznab path). Each step records Prowlarr's
//! clock (`at`, seconds after `T0`) and its history (event, success, `at`) when asked.
//!
//! Written to `verify/golden/<prowlarr>/limits/limits.json`. Loopback only, inside the rig
//! namespace.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, feed_items, kept_headers, mock, scrub_key};
use crate::compare_newznab::{RSS, answer, page};
use crate::compare_options::{CAPS, FILES, TORRENT, item_links, site_page};
use crate::compare_sync::set_field;
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

pub const SITE: &str = "tzlim";
pub const QUERY_LIMIT: u64 = 3;
pub const GRAB_LIMIT: u64 = 2;
/// Prowlarr's `limitsUnit`: 0 a day, 1 an hour.
pub const DAY: u64 = 0;
pub const HOUR: u64 = 1;

/// Unix seconds of an ISO 8601 UTC time as Prowlarr writes it (`2026-11-17T12:30:05.123Z`).
pub fn unix_of(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    let n = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    if b.len() < 19 {
        return None;
    }
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// The machine's (and so Prowlarr's) offset from UTC at `t`, in seconds, through `date(1)`.
fn local_offset(t: i64) -> i64 {
    let out = std::process::Command::new("date").arg("-d").arg(format!("@{t}")).arg("+%z").output().expect("date");
    let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let sign = if z.starts_with('-') { -1 } else { 1 };
    let digits: i64 = z.trim_start_matches(['+', '-']).parse().unwrap_or(0);
    sign * ((digits / 100) * 3600 + (digits % 100) * 60)
}

/// The first local half past twelve at least 20 minutes after `now` (unix seconds).
fn next_half_past_noon(now: i64) -> i64 {
    let offset = local_offset(now);
    let local = now + offset;
    let day = local.div_euclid(86_400) * 86_400;
    let mut t = day + 12 * 3600 + 1800;
    while t < local + 20 * 60 {
        t += 86_400;
    }
    t - offset
}

/// The site's requests in the mock's log: (method, URI, status).
fn upstream() -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == SITE)
        .map(|e| json!({"method": e["method"], "uri": e["uri"], "status": e["status"]}))
        .collect()
}

fn short(s: &str) -> String {
    s.chars().take(1500).collect()
}

/// The mock site: caps, the torrent files, and the page (or a 500) for every other request.
pub(crate) fn site_config(base: &str, failing: bool) -> Value {
    let mut routes =
        vec![json!({"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)})];
    for n in FILES {
        routes.push(
            json!({"path": format!("dl/{n}.torrent"), "content_type": "application/x-bittorrent", "body": TORRENT}),
        );
    }
    let fallback = if failing { answer(500, "text/plain", "broken") } else { answer(200, RSS, &site_page(base)) };
    json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": fallback})
}

struct Run {
    key: String,
    id: u64,
    item: Value,
    base: String,
    clock: rig::Clock,
    t0: i64,
    steps: Vec<Value>,
}

impl Run {
    fn at(&self) -> i64 {
        self.clock.now() - self.t0
    }

    fn get(&self, path: &str) -> http::Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn push(&mut self, mut step: Value) {
        if step.get("at").is_none() {
            step["at"] = json!(self.at());
        }
        self.steps.push(step);
    }

    /// A feed request: status, headers, the body (key scrubbed) when it holds no items, the
    /// number of items, the site's requests; returns each item's link.
    fn feed(&mut self, label: &str, path: &str) -> Vec<Option<String>> {
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let r = self.get(path);
        let done = self.at();
        std::thread::sleep(SETTLE);
        let up = upstream();
        let items = feed_items(&r.body);
        let mut answer = json!({"status": r.status, "headers": kept_headers(&r), "items": items.len(), "upstream": up});
        if items.is_empty() {
            answer["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        println!(
            "--- {label} (+{at} s): {} {} items, {} upstream",
            r.status,
            items.len(),
            answer["upstream"].as_array().map_or(0, Vec::len)
        );
        self.push(json!({"step": label, "at": at, "done": done, "path": path, "answer": answer}));
        item_links(&r.body)
    }

    /// A grab of a download link handed out before: Prowlarr's answer and the site's requests.
    fn grab(&mut self, label: &str, link: &str) {
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let r = http::get(link, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
        let done = self.at();
        std::thread::sleep(SETTLE);
        let location = r.header("location").map(|l| l.replace(&self.base, "{SITE}/"));
        let body = if r.status == 200 && r.body == TORRENT {
            "the torrent file".to_string()
        } else {
            short(&scrub_key(&r.body, &self.key))
        };
        let grab = json!({"status": r.status, "headers": kept_headers(&r), "location": location, "body": body, "upstream": upstream()});
        println!("--- {label} (+{at} s): {} {}", r.status, location.as_deref().unwrap_or(""));
        let path = link.split_once("9696").map_or(link, |(_, p)| p).replace(&self.key, "{APIKEY}");
        self.push(json!({"step": label, "at": at, "done": done, "link": path, "grab": grab}));
    }

    /// An API call recorded as a step (the indexer's test, the aggregate search).
    fn call(&mut self, label: &str, method: &str, path: &str, body: Option<&Value>) {
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let text = body.map(Value::to_string);
        let r = api(&self.key, method, path, text.as_deref());
        std::thread::sleep(SETTLE);
        let answer = json!({"status": r.status, "body": short(&scrub_key(&r.body, &self.key)), "upstream": upstream()});
        println!("--- {label} (+{at} s): {} {:.200}", r.status, r.body);
        self.push(json!({"step": label, "at": at, "path": path, "answer": answer}));
    }

    /// The indexer saved with a change.
    fn put(&mut self, label: &str, change: impl FnOnce(&mut Value)) {
        mock("DELETE", "/__mock/log", None);
        change(&mut self.item);
        let r =
            api(&self.key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", self.id), Some(&self.item.to_string()));
        assert!(r.status == 202 || r.status == 200, "{label}: {} {:.600}", r.status, r.body);
        self.item = r.json();
        std::thread::sleep(SETTLE);
        let limits = json!({
            "queryLimit": field(&self.item, "baseSettings.queryLimit"),
            "grabLimit": field(&self.item, "baseSettings.grabLimit"),
            "limitsUnit": field(&self.item, "baseSettings.limitsUnit"),
        });
        println!("--- {label}: {limits}");
        let up = upstream();
        self.push(json!({"step": label, "limits": limits, "upstream": up}));
    }

    /// A change Prowlarr refuses: its answer, the indexer left as it was.
    fn refused(&mut self, label: &str, change: impl FnOnce(&mut Value)) {
        let mut item = self.item.clone();
        change(&mut item);
        let r = api(&self.key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", self.id), Some(&item.to_string()));
        assert_eq!(r.status, 400, "{label}: {} {:.600}", r.status, r.body);
        let errors: Vec<Value> = r
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]}))
            .collect();
        println!("--- {label}: {errors:?}");
        self.push(json!({"step": label, "status": r.status, "errors": errors}));
    }

    /// Prowlarr's health after a `CheckHealth` command, and the indexer's status.
    fn health(&mut self, label: &str) {
        api(&self.key, "POST", "/api/v1/command", Some(&json!({"name": "CheckHealth"}).to_string()));
        std::thread::sleep(SETTLE);
        let health: Vec<Value> = api(&self.key, "GET", "/api/v1/health", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]}))
            .collect();
        let status: Vec<Value> = api(&self.key, "GET", "/api/v1/indexerstatus", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|s| json!({"indexerId": s["indexerId"], "disabledTill": s["disabledTill"].is_string()}))
            .collect();
        println!("--- {label}: health {health:?}; status {status:?}");
        self.push(json!({"step": label, "health": health, "indexer_status": status}));
    }

    /// Prowlarr's history, oldest first: event, success, Prowlarr's clock (`at`), and the query or
    /// grab's own data where it tells which request it was.
    fn history(&mut self, label: &str) {
        let r = api(&self.key, "GET", "/api/v1/history?page=1&pageSize=200&sortKey=date&sortDirection=ascending", None);
        assert_eq!(r.status, 200, "history: {}", r.body);
        let records = r.json()["records"].as_array().cloned().unwrap_or_default();
        let events: Vec<Value> = records
            .iter()
            .map(|h| {
                let at = h["date"].as_str().and_then(unix_of).map(|t| t - self.t0);
                let data = &h["data"];
                json!({
                    "event": h["eventType"], "successful": h["successful"], "at": at,
                    "query": data["query"], "queryType": data["queryType"], "source": data["source"],
                    "url": data["url"].as_str().map(|u| u.replace(&self.base, "{SITE}/")),
                    "grabTitle": data["grabTitle"], "elapsedTime": data["elapsedTime"].is_string() || data["elapsedTime"].is_number(),
                })
            })
            .collect();
        println!("--- {label}: {} events", events.len());
        self.push(json!({"step": label, "history": events}));
    }

    fn site(&mut self, label: &str, failing: bool) {
        let cfg = site_config(&self.base, failing);
        let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&cfg.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
        self.push(json!({"step": label}));
    }

    /// Steps the clock until Prowlarr reads `T0 + s`.
    fn advance(&mut self, label: &str, s: i64) {
        self.clock.advance_to(self.t0 + s);
        println!("--- {label}: clock at +{} s", self.at());
        self.push(json!({"step": label, "to": s}));
    }
}

fn field(item: &Value, name: &str) -> Value {
    item["fields"]
        .as_array()
        .and_then(|f| f.iter().find(|f| f["name"] == name))
        .map_or(Value::Null, |f| f["value"].clone())
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/limits"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let url = format!("http://127.0.7.1:{}/site/{SITE}", rig::MOCK_PORT);
    let base = format!("{url}/");
    let real = std::time::Instant::now();

    let data = rig::run_dir().join("prowlarr-limits");
    let _ = std::fs::remove_dir_all(&data);
    let clock = rig::Clock::new(&data);
    let mut prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    eprintln!("Prowlarr {} is up on the stepped clock", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, &url, None, None);
    set_field(&mut item, "baseSettings.queryLimit", json!(QUERY_LIMIT));
    set_field(&mut item, "baseSettings.grabLimit", json!(GRAB_LIMIT));
    set_field(&mut item, "baseSettings.limitsUnit", json!(HOUR));
    let t0 = next_half_past_noon(clock.now());
    let mut run = Run { key: key.clone(), id: 0, item, base: base.clone(), clock, t0, steps: Vec::new() };
    run.site("site up", false);
    run.clock.advance_to(t0);

    mock("DELETE", "/__mock/log", None);
    let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&run.item.to_string()));
    assert_eq!(r.status, 201, "adding the indexer failed: {} {:.600}", r.status, r.body);
    run.item = r.json();
    run.id = run.item["id"].as_u64().expect("id");
    let id = run.id;
    std::thread::sleep(SETTLE);
    let up = upstream();
    run.push(json!({"step": "add", "upstream": up}));

    let q = |s: &str| format!("/{id}/api?t=search&q={s}");
    let caps = format!("/{id}/api?t=caps");

    run.feed("caps", &caps);
    let links = run.feed("search one", &q("one"));
    run.advance("+20 min", 20 * 60);
    run.feed("search one again", &q("one"));
    run.feed("search two", &q("two"));
    run.feed("search three", &q("three"));
    run.feed("search four", &q("four"));
    run.feed("caps at the query limit", &caps);
    run.feed("rss at the query limit", &format!("/{id}/api?t=search"));
    run.feed("tvsearch at the query limit", &format!("/{id}/api?t=tvsearch&q=five"));
    run.feed("paging at the query limit", &format!("/{id}/api?t=search&q=one&offset=100"));
    run.feed("newznab path at the query limit", &format!("/api/v1/indexer/{id}/newznab?t=search&q=six"));
    run.call("indexer test at the query limit", "POST", "/api/v1/indexer/test?forceTest=true", Some(&run.item.clone()));
    run.call(
        "aggregate search at the query limit",
        "GET",
        &format!("/api/v1/search?query=seven&indexerIds={id}&type=search&limit=100&offset=0"),
        None,
    );
    run.health("health at the query limit");
    run.history("history at the query limit");

    // Grabs: a file, a magnet, then two files (the grab limit is 2). The feed holds releases 1, 2,
    // 3, 5, 6 and 7 (4 has no enclosure).
    let link = |n: usize| links.get(n).cloned().flatten().unwrap_or_else(|| panic!("no link for release {}", n + 1));
    run.grab("grab release 1 (file)", &link(0));
    run.grab("grab release 2 (magnet)", &link(1));
    run.grab("grab release 3 (file)", &link(2));
    run.grab("grab release 5 (file)", &link(3));
    run.grab("grab release 1 again", &link(0));
    run.feed("search at both limits", &q("eight"));
    run.health("health at both limits");
    run.history("history at both limits");

    prowlarr.proc.stop();
    let mut prowlarr = rig::start_prowlarr_clocked(&data, Some(&run.clock));
    run.push(json!({"step": "restarted"}));
    run.feed("search after the restart", &q("nine"));
    run.grab("grab after the restart", &link(4));

    run.advance("+35 min (past the hour boundary)", 35 * 60);
    run.feed("search past the hour boundary", &q("ten"));
    run.grab("grab past the hour boundary", &link(4));
    run.advance("+61 min (the first query an hour old)", 61 * 60);
    run.feed("search with the first query an hour old", &q("eleven"));
    run.feed("search after it", &q("twelve"));
    run.grab("grab with the first query an hour old", &link(4));
    run.advance("+85 min (every request an hour old)", 85 * 60);
    run.feed("search with every request an hour old", &q("thirteen"));
    run.grab("grab with every request an hour old", &link(4));
    run.history("history after the hour");

    run.put("unit a day", |i| set_field(i, "baseSettings.limitsUnit", json!(DAY)));
    run.feed("search, unit a day", &q("fourteen"));
    run.grab("grab, unit a day", &link(5));
    run.advance("+12 h (past local midnight)", 12 * 3600);
    run.feed("search past local midnight", &q("fifteen"));
    run.grab("grab past local midnight", &link(5));
    run.advance("+24 h 30 min (the first hour's queries a day old)", 24 * 3600 + 30 * 60);
    run.feed("search with the first hour a day old", &q("sixteen"));
    run.advance("+26 h (every request before midnight a day old)", 26 * 3600);
    run.feed("search with every request before midnight a day old", &q("seventeen"));
    run.grab("grab with every request before midnight a day old", &link(5));
    run.history("history after the day");

    run.put("query limit 20, grab limit 20", |i| {
        set_field(i, "baseSettings.queryLimit", json!(20));
        set_field(i, "baseSettings.grabLimit", json!(20));
    });
    run.put("query limit 1, grab limit 1", |i| {
        set_field(i, "baseSettings.queryLimit", json!(1));
        set_field(i, "baseSettings.grabLimit", json!(1));
    });
    run.feed("search at limit 1", &q("eighteen"));
    run.grab("grab at limit 1", &link(0));
    run.put("limits empty", |i| {
        set_field(i, "baseSettings.queryLimit", Value::Null);
        set_field(i, "baseSettings.grabLimit", Value::Null);
    });
    run.feed("search, limits empty", &q("nineteen"));
    run.grab("grab, limits empty", &link(0));
    run.refused("limits 0 (refused)", |i| {
        set_field(i, "baseSettings.queryLimit", json!(0));
        set_field(i, "baseSettings.grabLimit", json!(0));
    });
    run.refused("limits -1 (refused)", |i| {
        set_field(i, "baseSettings.queryLimit", json!(-1));
        set_field(i, "baseSettings.grabLimit", json!(-1));
    });

    // Which queries count: each kind alone in an hour of its own, the limit 1 an hour, then a
    // search that the limit refuses only if the first counted.
    run.advance("+52 h", 52 * 3600);
    run.put("query limit 1 an hour", |i| {
        set_field(i, "baseSettings.queryLimit", json!(1));
        set_field(i, "baseSettings.limitsUnit", json!(HOUR));
    });
    run.site("site failing", true);
    run.feed("search, site failing", &q("fails"));
    run.site("site up again", false);
    run.advance("+52 h 20 min", 52 * 3600 + 20 * 60);
    run.feed("search after the failed one", &q("after"));
    let probes = [
        ("rss", format!("/{id}/api?t=search")),
        ("tvsearch", format!("/{id}/api?t=tvsearch&q=tv")),
        ("paging", format!("/{id}/api?t=search&q=page&offset=100")),
        ("newznab path", format!("/api/v1/indexer/{id}/newznab?t=search&q=nz")),
    ];
    for (n, (kind, path)) in probes.iter().enumerate() {
        let h = 54 + 2 * n as i64;
        run.advance(&format!("+{h} h"), h * 3600);
        run.feed(kind, path);
        run.feed(&format!("search after {kind}"), &q(&format!("after{n}")));
    }
    run.health("health at the end");
    run.history("history at the end");
    prowlarr.proc.stop();

    let zone = local_offset(t0);
    let doc = json!({
        "prowlarr": version, "site": SITE, "url": url, "page": crate::compare_options::PAGE, "caps_page": CAPS,
        "clock": "stepped", "t0_local": "12:30", "utc_offset_s": zone,
        "query_limit": QUERY_LIMIT, "grab_limit": GRAB_LIMIT, "steps": run.steps,
    });
    std::fs::write(dir.join("limits.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nreal time {} s; Prowlarr's answers are in {}", real.elapsed().as_secs(), dir.display());
    true
}

/// Prowlarr's rule as recorded, replayed over the golden: the model dredgr's limits follow.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{DAY, GRAB_LIMIT, HOUR, QUERY_LIMIT, unix_of};
    use crate::rig;

    #[test]
    fn iso_times_read_as_unix_seconds() {
        assert_eq!(unix_of("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_of("2026-11-17T12:30:05.123Z"), Some(1_794_918_605));
        assert_eq!(unix_of("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(unix_of("bad"), None);
    }

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/limits/limits.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare limits`", path.display())),
        )
        .expect("json")
    }

    /// Requests counted against one limit: when each was let through.
    #[derive(Default)]
    struct Window {
        at: Vec<i64>,
    }

    impl Window {
        /// `None` when a request may go now; else the seconds until one may (Prowlarr's
        /// `Retry-After`): until the `limit`-th newest request leaves the window.
        fn refused(&self, now: i64, limit: Option<u64>, window: i64) -> Option<i64> {
            let limit = limit? as usize;
            let mut inside: Vec<i64> = self.at.iter().copied().filter(|&t| t > now - window).collect();
            if inside.len() < limit {
                return None;
            }
            inside.sort_unstable();
            Some(inside[inside.len() - limit] + window - now)
        }
    }

    fn message(kind: &str, limit: u64, window: i64) -> String {
        format!(
            "<error code=\"429\" description=\"User configurable Indexer {kind} Limit of {limit} in last {} hour(s) reached.\" />",
            window / 3600
        )
    }

    /// Every answer of the recording as the rule predicts it: which requests are refused (all of
    /// a feed's, caps included, and every grab, at the limit), with which text and `Retry-After`
    /// (to 2 s: the recorder's clock and Prowlarr's read whole seconds apart); which count
    /// (queries let through, failed ones and every kind of search included, not caps, not the
    /// indexer's test; grabs of files and of magnets); a rolling window of an hour or 24 h
    /// counted back from now, a request dated when it ended (a failed query after its retries),
    /// whatever the unit was when the request was made; nothing reset by a restart; no health
    /// issue, no back-off; the aggregate search leaves the indexer out without a word.
    #[test]
    fn prowlarrs_rule_predicts_every_answer() {
        let g = golden();
        let (mut queries, mut grabs) = (Window::default(), Window::default());
        let (mut query_limit, mut grab_limit, mut window) = (Some(QUERY_LIMIT), Some(GRAB_LIMIT), 3600);
        let mut checked = 0;
        for step in g["steps"].as_array().expect("steps") {
            let label = step["step"].as_str().expect("step");
            let now = step["at"].as_i64().expect("at");
            if let Some(l) = step.get("limits") {
                query_limit = l["queryLimit"].as_u64();
                grab_limit = l["grabLimit"].as_u64();
                window = match l["limitsUnit"].as_u64() {
                    Some(DAY) => 86_400,
                    Some(HOUR) => 3600,
                    other => panic!("{label}: unit {other:?}"),
                };
                continue;
            }
            if let Some(events) = step["history"].as_array() {
                let counted = |e: &&Value| {
                    e["event"] == "releaseGrabbed" || e["event"] == "indexerQuery" || e["event"] == "indexerRss"
                };
                assert_eq!(
                    events.iter().filter(counted).count(),
                    queries.at.len() + grabs.at.len(),
                    "{label}: history"
                );
                continue;
            }
            let check = |answer: &Value, kind: &str, limit: Option<u64>, refused: Option<i64>| {
                let retry = answer["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|h| h[0] == "retry-after"))
                    .and_then(|h| h[1].as_str())
                    .map(|r| r.parse::<i64>().expect("seconds"));
                let body = answer["body"].as_str().unwrap_or("");
                match refused {
                    Some(left) => {
                        assert_eq!(answer["status"], 429, "{label}");
                        assert!(body.ends_with(&message(kind, limit.expect("a limit"), window)), "{label}: {body}");
                        let retry = retry.expect("Retry-After");
                        assert!(
                            (-2..=2).contains(&(retry - left)),
                            "{label}: Retry-After {retry}, the rule says {left}"
                        );
                        assert_eq!(
                            answer["upstream"].as_array().map_or(0, Vec::len),
                            0,
                            "{label}: the site is not asked"
                        );
                        assert_eq!(
                            answer["headers"]
                                .as_array()
                                .and_then(|h| h.iter().find(|h| h[0] == "content-type"))
                                .map(|h| h[1].clone()),
                            Some("application/rss+xml".into()),
                            "{label}"
                        );
                    }
                    None => assert!(!body.contains("User configurable"), "{label}: refused, the rule lets it through"),
                }
            };
            if let Some(grab) = step.get("grab") {
                let refused = grabs.refused(now, grab_limit, window);
                check(grab, "Grab", grab_limit, refused);
                if refused.is_none() {
                    assert!(grab["status"] == 200 || grab["status"] == 301, "{label}: {}", grab["status"]);
                    grabs.at.push(step["done"].as_i64().expect("done"));
                }
                checked += 1;
            } else if let Some(answer) = step.get("answer") {
                let path = step["path"].as_str().expect("path");
                let refused = queries.refused(now, query_limit, window);
                if path.starts_with("/api/v1/indexer/test") {
                    assert_eq!(
                        (answer["status"].as_u64(), answer["body"].as_str()),
                        (Some(200), Some("{}")),
                        "{label}: the test is never refused"
                    );
                } else if path.starts_with("/api/v1/search") {
                    assert!(refused.is_some(), "{label}: recorded at the limit only");
                    assert_eq!(
                        (answer["status"].as_u64(), answer["body"].as_str()),
                        (Some(200), Some("[]")),
                        "{label}: left out without a word"
                    );
                } else {
                    check(answer, "Query", query_limit, refused);
                    if refused.is_none() && !path.contains("t=caps") {
                        queries.at.push(step["done"].as_i64().expect("done"));
                    }
                }
                checked += 1;
            } else if let Some(health) = step["health"].as_array() {
                assert!(
                    health.is_empty() && step["indexer_status"].as_array().is_some_and(Vec::is_empty),
                    "{label}: no health issue, no back-off"
                );
            }
        }
        assert_eq!(checked, 49, "requests in the recording");
    }
}

/// The recording replayed through dredgr's server in process: every request
/// Prowlarr was sent, at the time Prowlarr's clock read, to a site that answers as the mock did
/// and steps dredgr's clock to when Prowlarr's request ended; the restart through the store.
#[cfg(test)]
mod replay {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    use dredgr_server::api::{Snapshot, State, System};
    use dredgr_server::config::{IndexerConfig, IndexerOptions, LimitsUnit, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use dredgr_server::limits::KEPT_S;
    use serde_json::Value;

    use super::{DAY, GRAB_LIMIT, HOUR, QUERY_LIMIT};
    use crate::compare::feed_items;
    use crate::compare_options::item_links;
    use crate::compare_options::replay::{Got, Site, ask, asked, limits, serve, theirs};
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/limits/limits.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare limits`", path.display())),
        )
        .expect("json")
    }

    /// What dredgr does on purpose otherwise than Prowlarr here: none.
    const DIFFERENT: &[&str] = &[];

    fn header<'a>(answer: &'a Value, name: &str) -> Option<&'a str> {
        answer["headers"].as_array().and_then(|h| h.iter().find(|h| h[0] == name)).and_then(|h| h[1].as_str())
    }

    /// One answer against Prowlarr's: the status; at a limit Prowlarr's document exactly, as a
    /// feed, with its `Retry-After` (to 2 s: Prowlarr's clock read whole seconds after the
    /// recorder's); the back-off's answer by its start (its date is the run's).
    fn same_answer(label: &str, got: &Got, theirs_answer: &Value) {
        let status = theirs_answer["status"].as_u64().expect("status") as u16;
        assert_eq!(got.status, status, "{label}: {}", got.body);
        if status != 429 {
            return;
        }
        let their_body = theirs_answer["body"].as_str().expect("body");
        let their_retry: i64 = header(theirs_answer, "retry-after").expect("Retry-After").parse().expect("seconds");
        let retry: i64 = got.retry_after.as_deref().expect("Retry-After").parse().expect("seconds");
        assert_eq!(got.content_type.as_deref(), Some("application/rss+xml"), "{label}");
        if their_body.contains("User configurable") {
            assert_eq!(got.body, their_body, "{label}");
            assert!((retry - their_retry).abs() <= 2, "{label}: Retry-After {retry}, Prowlarr's {their_retry}");
        } else {
            assert!(
                their_body.contains("Indexer is disabled till ")
                    && got.body.contains("<error code=\"429\" description=\"Indexer is disabled till "),
                "{label}: {}",
                got.body
            );
            assert_eq!(retry, their_retry, "{label}: the back-off's Retry-After");
        }
    }

    /// Every request of the recording as Prowlarr answered it: refused at the query and grab
    /// limits with its text and `Retry-After`, the site not asked; counted as Prowlarr counts
    /// (every query and grab let through, failed ones too, not caps, not the test); the rolling
    /// window of an hour, then a day, over the uses made under the other unit; the count kept
    /// through a restart (through the store) and through every change of the limits; the test
    /// never refused; no health issue at the limits.
    #[tokio::test]
    async fn limits_as_prowlarr() {
        let g = golden();
        let site = Arc::new(Site::default());
        let addr = serve(Arc::clone(&site)).await;
        let base = format!("http://{addr}/site/tzlim/");
        *site.base.lock().unwrap() = base.clone();
        let generic = TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        let options = IndexerOptions {
            query_limit: Some(QUERY_LIMIT as u32),
            grab_limit: Some(GRAB_LIMIT as u32),
            limits_unit: LimitsUnit::Hour,
            ..IndexerOptions::default()
        };
        let mut cfg = IndexerConfig {
            id: 1,
            name: "tzlim".into(),
            definition: None,
            torznab: Some(generic),
            native: None,
            newznab: None,
            base_url: format!("http://{addr}/site/tzlim"),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options,
            source: Default::default(),
        };

        let dir = std::env::temp_dir().join(format!("dredgr-xtask-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let file = vec![cfg.clone()];
        store
            .call(move |c| {
                dredgr_server::store::indexers::sync_file(c, &file).expect("sync");
                Ok(())
            })
            .await
            .expect("store");
        let saver = dredgr_server::store::Saver::new(store.clone());
        let built = |cfg: &IndexerConfig, uses| {
            Arc::new(Indexer::with_limits(cfg.clone(), limits()).saving(&saver, None, None, uses))
        };
        let s = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(Snapshot {
                indexers: [(1, built(&cfg, None))].into_iter().collect(),
            }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: System { store: Some(store.clone()), saver: Some(Arc::clone(&saver)), ..System::default() },
        });
        // The recording's T0 is now: the saver drops what is a day older than the real time.
        let t0 = dredgr_server::indexer::unix_now();
        let ended: Arc<Mutex<Option<i64>>> = Arc::default();
        {
            let (s, ended) = (Arc::clone(&s), Arc::clone(&ended));
            *site.answered.lock().unwrap() = Some(Box::new(move || {
                if let Some(t) = *ended.lock().unwrap() {
                    s.system.clock.set(t0 + t);
                }
            }));
        }
        // As the API's change does (`native::indexers::build`).
        let change = |cfg: &IndexerConfig| {
            let old = s.indexer(1).expect("indexer");
            let ix =
                Arc::new(Indexer::with_limits(cfg.clone(), limits()).saving(&saver, None, None, None).continuing(&old));
            s.config.replace(Snapshot { indexers: [(1, ix)].into_iter().collect() });
        };
        // The uses of the day before `at` (seconds after T0).
        let counted = |at: i64| {
            let u = s.indexer(1).expect("indexer").uses();
            u.queries.iter().chain(&u.grabs).filter(|&&t| t > t0 + at - KEPT_S).count()
        };

        let mut found = BTreeSet::new();
        let mut links: Vec<(String, String)> = Vec::new();
        let mut paths_seen = BTreeSet::new();
        let mut checked = 0;
        for step in g["steps"].as_array().expect("steps") {
            let label = step["step"].as_str().expect("step");
            let at = step["at"].as_i64().expect("at");
            s.system.clock.set(t0 + at);
            *ended.lock().unwrap() = step["done"].as_i64();
            asked(&site);
            if let Some(l) = step.get("limits") {
                cfg.options.query_limit = l["queryLimit"].as_u64().map(|n| n as u32);
                cfg.options.grab_limit = l["grabLimit"].as_u64().map(|n| n as u32);
                cfg.options.limits_unit = match l["limitsUnit"].as_u64() {
                    Some(DAY) => LimitsUnit::Day,
                    Some(HOUR) => LimitsUnit::Hour,
                    other => panic!("{label}: unit {other:?}"),
                };
                change(&cfg);
                continue;
            }
            if step["status"] == 400 {
                // 0 is refused by dredgr's check (the API's and the file's); -1 does not fit
                // the field (refused by the API's reading, `native::tests`).
                let mut refused = cfg.options.clone();
                refused.query_limit = Some(0);
                assert_eq!(refused.problem(false).map(|p| p.api), Some("queryLimit"), "{label}");
                refused.query_limit = None;
                refused.grab_limit = Some(0);
                assert_eq!(refused.problem(false).map(|p| p.api), Some("grabLimit"), "{label}");
                continue;
            }
            match label {
                "site up" | "site up again" | "site failing" => {
                    *site.failing.lock().unwrap() = label == "site failing";
                    continue;
                }
                _ if step.get("to").is_some() => continue,
                "add" => continue,
                "restarted" => {
                    // As `main` starts: the uses as the store holds them after a clean stop.
                    saver.flush().await;
                    let now = s.now();
                    let mut uses = store.call(move |c| dredgr_server::store::uses::load(c, now)).await.expect("load");
                    let before = s.indexer(1).expect("indexer").uses();
                    let ix = built(&cfg, uses.remove(&1));
                    assert_eq!(ix.uses(), before, "{label}: the store gave back every use");
                    s.config.replace(Snapshot { indexers: [(1, ix)].into_iter().collect() });
                    continue;
                }
                _ => {}
            }
            if let Some(events) = step["history"].as_array() {
                let theirs_counted = events
                    .iter()
                    .filter(|e| {
                        (e["event"] == "releaseGrabbed" || e["event"] == "indexerQuery" || e["event"] == "indexerRss")
                            && e["at"].as_i64().is_some_and(|t| t > at - KEPT_S)
                    })
                    .count();
                assert_eq!(counted(at), theirs_counted, "{label}: counted as Prowlarr's events of the last day");
                continue;
            }
            if step.get("health").is_some() {
                let got = ask(&s, "/dredgr/v1/health/checks?apikey=k").await;
                assert_eq!((got.status, got.body.as_str()), (200, "[]"), "{label}: no health issue at a limit");
                assert!(
                    s.indexer(1).expect("indexer").status(s.now_ms()).disabled_until.is_none(),
                    "{label}: no back-off"
                );
                continue;
            }
            if let Some(grab) = step.get("grab") {
                let their_link = step["link"].as_str().expect("link");
                let file = their_link.split("&file=").nth(1).map(dredgr_server::api::form_decode).expect("file");
                let ours = links
                    .iter()
                    .find(|(title, _)| *title == file)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| panic!("{label}: no release {file}"));
                let before = counted(at);
                let got = ask(&s, ours.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                same_answer(label, &got, grab);
                assert_eq!(got.location.as_deref(), grab["location"].as_str(), "{label}");
                assert_eq!(asked(&site), theirs(&grab["upstream"]), "{label}: the site's requests");
                let let_through = grab["status"] != 429;
                assert_eq!(
                    counted(at.max(step["done"].as_i64().expect("done"))),
                    before + usize::from(let_through),
                    "{label}: counted when let through"
                );
                checked += 1;
                continue;
            }
            let Some(answer) = step.get("answer") else { panic!("{label}: an unknown step") };
            let path = step["path"].as_str().expect("path");
            let before = counted(at);
            if path.starts_with("/api/v1/indexer/test") {
                let ix = s.indexer(1).expect("indexer");
                assert!(
                    ix.test(&s, tokio::time::Instant::now() + std::time::Duration::from_secs(10)).await.is_ok(),
                    "{label}: the test is never refused"
                );
                assert_eq!(counted(at), before, "{label}: not counted");
                let (ours, their) = (asked(&site), theirs(&answer["upstream"]));
                if ours != their {
                    found.insert(format!("{label}: requests: prowlarr {their:?} | dredgr {ours:?}"));
                }
                checked += 1;
                continue;
            }
            if path.starts_with("/api/v1/search") {
                // EXPLAINED prowlarr-api-search: where Prowlarr leaves the indexer at its limit
                // out of the aggregate search without a word, dredgr's 400 says why.
                assert_eq!(
                    (answer["status"].as_u64(), answer["body"].as_str()),
                    (Some(200), Some("[]")),
                    "{label}: Prowlarr's answer"
                );
                let got = ask(&s, &format!("{path}&apikey=k")).await;
                assert_eq!(got.status, 400, "{label}: {}", got.body);
                let why =
                    serde_json::from_str::<Value>(&got.body).expect("JSON")["description"].as_str().map(str::to_string);
                assert!(
                    why.as_deref().is_some_and(
                        |d| d.contains(": User configurable Indexer Query Limit of ") && d.ends_with(" reached.")
                    ),
                    "{label}: {why:?}"
                );
                assert_eq!(asked(&site), theirs(&answer["upstream"]), "{label}: the site is not asked");
                assert_eq!(counted(at), before, "{label}: not counted");
                checked += 1;
                continue;
            }
            // A finished search is shared with an identical one for the hosts' spacing:
            // Prowlarr asked the site again, so the replay waits as the recording did.
            if !paths_seen.insert(path.to_string()) {
                tokio::time::sleep(dredgr_server::transport::HOST_SPACING + std::time::Duration::from_millis(100))
                    .await;
            }
            let got = ask(&s, &format!("{path}&apikey=k")).await;
            same_answer(label, &got, answer);
            let (ours, their) = (asked(&site), theirs(&answer["upstream"]));
            if ours != their {
                found.insert(format!("{label}: requests: prowlarr {their:?} | dredgr {ours:?}"));
            }
            if got.status == 200 {
                assert_eq!(
                    feed_items(&got.body).len() as u64,
                    answer["items"].as_u64().expect("items"),
                    "{label}: items"
                );
                if links.is_empty() {
                    let titles = feed_items(&got.body).into_iter().map(|i| i.get("title").cloned().unwrap_or_default());
                    links = titles.zip(item_links(&got.body)).filter_map(|(t, l)| Some((t, l?))).collect();
                }
            }
            let let_through =
                !answer["body"].as_str().is_some_and(|b| b.contains("User configurable")) && !path.contains("t=caps");
            assert_eq!(
                counted(at.max(step["done"].as_i64().expect("done"))),
                before + usize::from(let_through),
                "{label}: counted when let through"
            );
            checked += 1;
        }
        assert_eq!(checked, 49, "requests in the recording");
        let expected: BTreeSet<String> = DIFFERENT.iter().map(|d| d.to_string()).collect();
        assert_eq!(found, expected, "differences other than the declared ones");
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
