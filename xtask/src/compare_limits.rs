//! `cargo xt compare limits`: what the pinned Prowlarr answers once an indexer's query limit or
//! grab limit is reached, which requests count, and when the window lets them through again.
//! Prowlarr runs on the stepped clock: the hours and days the windows take are clock steps.
//!
//! The scenario, stored in the golden (`crate::scenario`): one Generic Torznab indexer (the site
//! of `compare options`: `rig/pages/tz-magnets.xml`, torrent files at `dl/<n>.torrent`) with a
//! query limit of 3 and a grab limit of 2 an hour; the first request at a local half hour (`T0`,
//! 12:30), so a window counted per calendar hour or day reads otherwise than one counted back
//! from now. Steps: requests of every kind until both limits are reached and at them, health
//! and status; a restart; the clock stepped past the hour boundary and past the first query's
//! hour; the unit made a day, stepped past midnight and past the day; the limits lifted; which
//! kinds of query count (a failed one, RSS, tvsearch, paging, the Newznab path). Each step
//! records Prowlarr's clock (`at`, seconds after `T0`) and its history when asked.
//!
//! Written to `verify/golden/<prowlarr>/limits/limits.json`. Loopback only, inside the rig
//! namespace.

/// Unix seconds of an ISO 8601 UTC time as Prowlarr writes it (`2026-11-17T12:30:05.123Z`).
/// The limits the stored scenario sets.
#[cfg(test)]
const QUERY_LIMIT: u64 = 3;
#[cfg(test)]
const GRAB_LIMIT: u64 = 2;
/// Prowlarr's `limitsUnit`: 0 a day, 1 an hour.
#[cfg(test)]
const DAY: u64 = 0;
#[cfg(test)]
const HOUR: u64 = 1;

pub fn unix_of(iso: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let days = dredgr_engine::date::days_from_civil(n(0..4)?, n(5..7)? as u32, n(8..10)? as u32);
    Some(days * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?)
}

pub fn run() -> bool {
    crate::scenario::run_topic("limits", &[("", "limits/limits.json")])
}

/// Prowlarr's rule as recorded, replayed over the golden: the model dredgr's limits follow.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{DAY, GRAB_LIMIT, HOUR, QUERY_LIMIT, unix_of};

    #[test]
    fn iso_times_read_as_unix_seconds() {
        assert_eq!(unix_of("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_of("2026-11-17T12:30:05.123Z"), Some(1_794_918_605));
        assert_eq!(unix_of("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(unix_of("bad"), None);
    }

    fn golden() -> Value {
        crate::compare::golden_json("limits/limits.json", "limits")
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
    use dredgr_server::config::{IndexerConfig, IndexerOptions, LimitsUnit};
    use dredgr_server::indexer::Indexer;
    use dredgr_server::limits::KEPT_S;
    use serde_json::Value;

    use super::{DAY, GRAB_LIMIT, HOUR, QUERY_LIMIT};
    use crate::compare::feed_items;
    use crate::compare_options::item_links;
    use crate::compare_options::replay::{Got, Site, ask, asked, limits, serve, theirs};

    fn golden() -> Value {
        crate::compare::golden_json("limits/limits.json", "limits")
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
        let options = IndexerOptions {
            query_limit: Some(QUERY_LIMIT as u32),
            grab_limit: Some(GRAB_LIMIT as u32),
            limits_unit: LimitsUnit::Hour,
            ..IndexerOptions::default()
        };
        let mut cfg =
            IndexerConfig { options, ..IndexerConfig::torznab_test(1, "tzlim", format!("http://{addr}/site/tzlim")) };

        let dir = dredgr_server::testkit::dir("xtask-limits");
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
        let s = Arc::new(State::test(
            std::time::Duration::from_secs(20),
            [(1, built(&cfg, None))].into_iter().collect(),
            System { store: Some(store.clone()), saver: Some(Arc::clone(&saver)), ..System::default() },
        ));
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
