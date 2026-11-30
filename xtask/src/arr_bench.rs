//! `cargo xtask arr bench`: row F3 (VERIFICATION 3.3), the search and RSS wall time a real
//! Sonarr and Radarr see, through dredgr and through Prowlarr, inside the rig (D-113).
//!
//! The mock serves 20 sites, JSON and HTML in turn, with latencies from 60 ms to 1.5 s (each with
//! 10% jitter) and 5 to 90 releases each. dredgr and Prowlarr get an indexer for every site.
//! Each app is started once on a fresh data directory so that it creates its database, stopped,
//! given two tags (`dredgr`, `prowlarr`), two series (Sonarr) or movies (Radarr), one per tag, and
//! RSS sync switched off, then started again. It gets 20 Torznab indexers per manager, tagged
//! with the manager's tag: an interactive search for the `dredgr` series or movie goes to
//! dredgr's 20 indexers only, the other to Prowlarr's, in one app process, so both managers
//! meet the same warmed-up app. RSS syncs reach every RSS-enabled indexer whatever the tags, so
//! before each one only the manager's own indexers are left RSS-enabled (one bulk update,
//! outside the timed part).
//!
//! Timed: the app's answer to `GET /api/v3/release?episodeId=` (`?movieId=`) as its client sees
//! it, and the duration the app records for an `RssSync` command. The two managers alternate,
//! in turns of A B then B A. The app keeps requests to one of its indexers 2 s apart; every
//! operation starts at least 2.1 s after the same manager's previous one ended, and 0.3 s after
//! any operation, so that wait never falls inside a timed part. Warm-up operations come first and
//! are not recorded. Rows `F3s` and `F3sr` (Sonarr search, RSS), `F3r` and `F3rr` (Radarr), one
//! run section per manager in `bench/LOG.md` and `bench/log.jsonl` (not with `F3_NO_LOG=1`).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::arr::{api, start_dredgr, start_prowlarr, Site};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::rig::{self, Arr, Sut};
use crate::stats::{percentile, Run, OTHERS_WARN_CORES};

const SITES: usize = 20;
/// Site latencies in ms; sites 2k and 2k+1 (one JSON, one HTML) get entry k.
pub(crate) const LATENCY_MS: [u64; SITES / 2] = [60, 100, 150, 220, 300, 400, 550, 750, 1000, 1500];
/// Releases a site holds, by site number modulo 5 (all below 100: one page per search).
const TOTALS: [usize; 5] = [5, 15, 30, 60, 90];
const WARM_SEARCHES: usize = 3;
const WARM_RSS: usize = 2;
const SEARCHES: usize = 20;
const RSS_SYNCS: usize = 8;
/// The app keeps requests to one indexer this far apart (`HttpIndexerBase.RateLimit`, 2 s).
const SAME_MANAGER_GAP: Duration = Duration::from_millis(2100);
const ANY_GAP: Duration = Duration::from_millis(300);

fn sites() -> Vec<(Site, Value)> {
    (0..SITES)
        .map(|k| {
            let kind = if k % 2 == 0 { "json" } else { "html" };
            let name = format!("f3{kind}{k}");
            // Own loopback addresses: no other xtask uses 127.0.13.x.
            let url = format!("http://127.0.13.{}:{}/site/{name}/", k + 1, rig::MOCK_PORT);
            let latency = LATENCY_MS[k / 2];
            let config = json!({"kind": kind, "total": TOTALS[k % 5], "latency_ms": latency, "jitter_ms": latency / 10});
            (Site { kind, name, url, id: k as u64 + 1 }, config)
        })
        .collect()
}

/// One manager as one app sees it: its tag, its indexers in the app, what it searches for.
struct Side<'a> {
    sut: &'a Sut,
    tag: u64,
    app_ids: Vec<u64>,
    /// `episodeId=1` or `movieId=2`.
    search_query: String,
}

/// The database rows that make the two searches possible. Sonarr: series 1 (`Mock Release
/// 0002`, tag 1) and 2 (`... 0003`, tag 2), ten episodes of season 1 each; the mock's release
/// `n` is called `Mock.Release.{n+1:04}.S01E{n+1:02}...` and is TV unless `n % 3 == 0`, so each
/// searched episode (series 1 S01E02, series 2 S01E03) matches one TV release on every site
/// (0001 would be a movie). Radarr: movies 1 and 2 alike, with the same titles. Ids are TVDB-, TMDB- and IMDb-like so the request could carry them. Nothing is
/// monitored: an RSS sync then approves nothing, so no release is parked as pending (without a
/// download client) and carried into the next sync's report count; interactive searches do not
/// depend on it.
fn seed_sql(app: &str) -> String {
    let now = "2026-11-14 00:00:00Z";
    let mut sql = String::from(
        "BEGIN;\n\
         INSERT INTO Tags (Id, Label) VALUES (1, 'dredgr'), (2, 'prowlarr');\n\
         DELETE FROM Config WHERE Key = 'rsssyncinterval';\n\
         INSERT INTO Config (Key, Value) VALUES ('rsssyncinterval', '0');\n",
    );
    for n in 1..=2u32 {
        let t = n + 1;
        let title = format!("Mock Release {t:04}");
        let clean = format!("mockrelease{t:04}");
        let slug = format!("mock-release-{t:04}");
        if app == "sonarr" {
            sql += &format!(
                "INSERT INTO Series (Id, TvdbId, TvRageId, TvMazeId, ImdbId, Title, TitleSlug, CleanTitle, SortTitle, Status, \
                 Overview, AirTime, Images, Path, Monitored, SeasonFolder, LastInfoSync, Runtime, SeriesType, Network, \
                 UseSceneNumbering, FirstAired, LastAired, Year, Seasons, Actors, Ratings, Genres, Certification, QualityProfileId, \
                 Tags, Added, OriginalLanguage, MonitorNewItems, TmdbId, MalIds, AniListIds) VALUES \
                 ({n}, {tvdb}, 0, 0, 'tt99{n:05}', '{title}', '{slug}', '{clean}', '{sort}', 0, \
                 '', '21:00', '[]', '/tv/{title}', 0, 1, '{now}', 45, 0, 'Mock', \
                 0, '2026-01-05 21:00:00Z', '2026-03-09 21:00:00Z', 2026, '[{{\"seasonNumber\":1,\"monitored\":false,\"images\":[]}}]', '[]', \
                 '{{\"votes\":0,\"value\":0}}', '[]', '', 1, '[{n}]', '{now}', 1, 0, 0, '[]', '[]');\n",
                tvdb = 990_000 + n,
                sort = title.to_lowercase(),
            );
            for e in 1..=10u32 {
                sql += &format!(
                    "INSERT INTO Episodes (SeriesId, SeasonNumber, EpisodeNumber, Title, Overview, EpisodeFileId, Monitored, AirDateUtc, \
                     AirDate, Ratings, Images, UnverifiedSceneNumbering, TvdbId, Runtime) VALUES \
                     ({n}, 1, {e}, 'Episode {e}', '', 0, 0, '2026-{m:02}-{d:02} 21:00:00Z', '2026-{m:02}-{d:02}', '{{\"votes\":0,\"value\":0}}', '[]', 0, {tvdb}, 45);\n",
                    m = 1 + (e - 1) / 4,
                    d = 5 + 7 * ((e - 1) % 4),
                    tvdb = 9_900_000 + n * 100 + e,
                );
            }
        } else {
            sql += &format!(
                "INSERT INTO MovieMetadata (Id, TmdbId, ImdbId, Images, Genres, Title, SortTitle, CleanTitle, OriginalTitle, \
                 CleanOriginalTitle, OriginalLanguage, Status, LastInfoSync, Runtime, InCinemas, PhysicalRelease, DigitalRelease, \
                 Year, Ratings, Recommendations, Certification, Studio, Overview, Website, Popularity, Keywords) VALUES \
                 ({n}, {tmdb}, 'tt99{n:05}', '[]', '[]', '{title}', '{sort}', '{clean}', '{title}', \
                 '{clean}', 1, 3, '{now}', 110, '2026-01-09 00:00:00Z', '2026-04-14 00:00:00Z', '2026-03-24 00:00:00Z', \
                 2026, '{{}}', '[]', '', 'Mock', '', '', 0, '[]');\n\
                 INSERT INTO Movies (Id, Path, Monitored, QualityProfileId, Added, Tags, MovieFileId, MinimumAvailability, MovieMetadataId) \
                 VALUES ({n}, '/movies/{title} (2026)', 0, 1, '{now}', '[{n}]', 0, 3, {n});\n",
                tmdb = 990_000 + n,
                sort = title.to_lowercase(),
            );
        }
    }
    sql + "COMMIT;\n"
}

fn sqlite(db: &Path, sql: &str) {
    use std::io::Write as _;
    let mut child = Command::new("sqlite3")
        .arg("-bail")
        .arg(db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("sqlite3 (the SQLite shell) is needed to seed the apps' databases: {e}"));
    child.stdin.take().expect("stdin").write_all(sql.as_bytes()).expect("write sql");
    let out = child.wait_with_output().expect("sqlite3");
    assert!(out.status.success(), "sqlite3 {}: {}", db.display(), String::from_utf8_lossy(&out.stderr));
}

/// A fresh app on `dir` with the rows of `seed_sql`: started once so that it migrates its
/// database, stopped, seeded, started again on the same data directory. Also `cargo xtask arr`'s
/// apps, whose grabs need a series or movie to search.
pub(crate) fn start_seeded(name: &'static str, dir: &Path) -> Arr {
    start_seeded_with(name, dir, "")
}

/// [`start_seeded`], then `extra` (SQL) run on the seeded database before the app starts again.
pub(crate) fn start_seeded_with(name: &'static str, dir: &Path, extra: &str) -> Arr {
    let first = rig::start_arr(name, dir, true);
    eprintln!("{name} {}: database created in {:.1} s; stopping it to seed", first.version, first.ready_after.as_secs_f64());
    drop(first);
    sqlite(&dir.join(format!("{name}.db")), &seed_sql(name));
    if !extra.is_empty() {
        sqlite(&dir.join(format!("{name}.db")), extra);
    }
    let app = rig::start_arr(name, dir, false);
    eprintln!("{name} started again on the seeded database in {:.1} s", app.ready_after.as_secs_f64());
    app
}

/// Add one Torznab indexer per site to the app, pointing at the manager, tagged with its tag.
/// Saved without the app's Test (`forceSave`): the warm-up searches fetch caps and pages.
fn add_indexers(app: &Arr, schema: &[Value], m: &Sut, tag: u64, sites: &[Site], cats: &[u32]) -> Vec<u64> {
    let template = schema.iter().find(|i| i["implementation"] == "Torznab").expect("Torznab in the app's schema");
    sites
        .iter()
        .map(|s| {
            let mut item = template.clone();
            item["name"] = json!(format!("{} {}", m.name, s.name));
            item["enableRss"] = json!(false);
            item["enableAutomaticSearch"] = json!(true);
            item["enableInteractiveSearch"] = json!(true);
            item["priority"] = json!(25);
            item["tags"] = json!([tag]);
            for field in item["fields"].as_array_mut().expect("fields") {
                match field["name"].as_str() {
                    Some("baseUrl") => field["value"] = json!(format!("{}/{}/", m.base, s.id)),
                    Some("apiPath") => field["value"] = json!("/api"),
                    Some("apiKey") => field["value"] = json!(m.key),
                    Some("categories") => field["value"] = json!(cats),
                    _ => {}
                }
            }
            let r = api(&app.url(""), &app.key, "POST", "/api/v3/indexer?forceSave=true", Some(&item.to_string()));
            assert_eq!(r.status, 201, "{}: adding {}'s indexer {} failed: {} {:.300}", app.name, m.name, s.name, r.status, r.body);
            r.json()["id"].as_u64().expect("indexer id")
        })
        .collect()
}

/// Sleep until `SAME_MANAGER_GAP` after this manager's last operation and `ANY_GAP` after any.
fn wait_turn(last_end: Option<Instant>, last_any: Option<Instant>) {
    let mut at = Instant::now();
    if let Some(t) = last_end {
        at = at.max(t + SAME_MANAGER_GAP);
    }
    if let Some(t) = last_any {
        at = at.max(t + ANY_GAP);
    }
    let now = Instant::now();
    if at > now {
        std::thread::sleep(at - now);
    }
}

/// What the mock saw of one operation's site requests: (requests, the sites not asked exactly
/// once with their request counts if any, slowest site answer in ms, unix µs of the first
/// request, unix µs of the last answer).
fn site_span(mark: u64, sites: &[Site]) -> (usize, Option<Value>, f64, u64, u64) {
    let entries: Vec<Value> = mock_log_since(mark).into_iter().filter(|e| e["site"].as_str().is_some_and(|s| s.starts_with("f3"))).collect();
    let mut per_site: BTreeMap<String, usize> = sites.iter().map(|s| (s.name.clone(), 0)).collect();
    for e in &entries {
        *per_site.entry(e["site"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    per_site.retain(|_, n| *n != 1);
    let misrouted = (!per_site.is_empty()).then(|| json!(per_site));
    let first = entries.iter().filter_map(|e| e["recv_us"].as_u64()).min().unwrap_or(0);
    let last = entries.iter().filter_map(|e| e["resp_us"].as_u64()).max().unwrap_or(0);
    let slowest = entries
        .iter()
        .filter_map(|e| Some(e["resp_us"].as_u64()?.saturating_sub(e["recv_us"].as_u64()?)))
        .max()
        .unwrap_or(0);
    (entries.len(), misrouted, slowest as f64 / 1e3, first, last)
}

/// One timed operation: wall time (ms), releases or reports, site requests, slowest site (ms),
/// before the first site request and after the last site answer (ms).
#[derive(Clone, Copy)]
struct Sample {
    ms: f64,
    items: usize,
    /// The app's answer held every release the sites hold in its category, each site's in full.
    complete: bool,
    site_requests: usize,
    slowest_site: f64,
    before_sites: f64,
    after_sites: f64,
}

/// Releases a site of `total` holds in the app's category: the mock's release `n` is a movie when
/// `n % 3 == 0`, TV otherwise.
fn expected(app: &str, total: usize) -> usize {
    let movies = total.div_ceil(3);
    if app == "sonarr" { total - movies } else { movies }
}

/// Sites whose releases the app's answer does not hold in full, as the app's indexer for each
/// site saw it: the site, releases got, releases due, and the sites the got releases' links name
/// (`/site/<name>/` in the guid) with how many of each.
fn short_sites(app: &str, side: &Side, sites: &[Site], releases: &[Value]) -> Vec<Value> {
    let mut got: Vec<BTreeMap<String, usize>> = vec![BTreeMap::new(); sites.len()];
    for r in releases {
        if let Some(k) = r["indexerId"].as_u64().and_then(|id| side.app_ids.iter().position(|&a| a == id)) {
            let from = r["guid"].as_str().and_then(|g| g.split_once("/site/")?.1.split('/').next()).unwrap_or("?").to_string();
            *got[k].entry(from).or_default() += 1;
        }
    }
    sites
        .iter()
        .zip(got)
        .enumerate()
        .filter_map(|(k, (s, from))| {
            let want = expected(app, TOTALS[k % 5]);
            let n: usize = from.values().sum();
            (n != want || from.keys().any(|f| *f != s.name)).then(|| json!({"site": s.name, "got": n, "due": want, "links_of": from}))
        })
        .collect()
}

fn search(app: &Arr, side: &Side, sites: &[Site]) -> (Sample, Vec<Value>, Vec<Value>) {
    let mark = log_mark();
    let r = crate::http::request("GET", &app.url(&format!("/api/v3/release?{}", side.search_query)), &[("X-Api-Key", &app.key)], None, 120)
        .unwrap_or_else(|e| panic!("{} search through {}: {e}", app.name, side.sut.name));
    assert_eq!(r.status, 200, "{} search through {}: {} {:.300}", app.name, side.sut.name, r.status, r.body);
    let releases = r.json().as_array().cloned().unwrap_or_default();
    let (site_requests, misrouted, slowest_site, first, last) = site_span(mark, sites);
    let mut short = short_sites(app.name, side, sites, &releases);
    if let Some(m) = misrouted {
        short.push(json!({"site_requests_not_one": m}));
    }
    let sample = Sample {
        ms: r.total_ms(),
        items: releases.len(),
        complete: short.is_empty(),
        site_requests,
        slowest_site,
        before_sites: first.saturating_sub(r.sent_us) as f64 / 1e3,
        after_sites: r.done_us.saturating_sub(last) as f64 / 1e3,
    };
    (sample, releases, short)
}

/// Microseconds of a .NET `TimeSpan` as the apps write it (`00:00:02.6684712`, `1.02:03:04`).
fn timespan_us(t: &str) -> Option<u64> {
    let (days, rest) = match t.split_once('.') {
        Some((d, r)) if r.contains(':') => (d.parse::<u64>().ok()?, r),
        _ => (0, t),
    };
    let (hms, frac) = rest.split_once('.').unwrap_or((rest, "0"));
    let mut f = hms.split(':').map(|v| v.parse::<u64>().ok());
    let (h, m, s) = (f.next()??, f.next()??, f.next()??);
    let micros: u64 = format!("{:0<6}", frac.get(..6).unwrap_or(frac)).parse().ok()?;
    Some((((days * 24 + h) * 60 + m) * 60 + s) * 1_000_000 + micros)
}

/// The app's own duration of an `RssSync` through `sides[i]` (from its command record), with
/// what the mock saw. Only that manager's indexers are left RSS-enabled first, then the turn is
/// waited for.
fn rss_sync(app: &Arr, sides: &[Side], sites: &[Site], i: usize, last_end: Option<Instant>, last_any: Option<Instant>, want: usize) -> (Sample, Option<Value>) {
    let side = &sides[i];
    for other in sides {
        let r = api(
            &app.url(""),
            &app.key,
            "PUT",
            "/api/v3/indexer/bulk",
            Some(&json!({"ids": other.app_ids, "enableRss": other.tag == side.tag}).to_string()),
        );
        assert!((200..300).contains(&r.status), "{}: bulk indexer update: {} {:.300}", app.name, r.status, r.body);
    }
    wait_turn(last_end, Some(last_any.map_or_else(Instant::now, |t| t.max(Instant::now()))));
    let mark = log_mark();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/command", Some(&json!({"name": "RssSync"}).to_string()));
    assert_eq!(r.status, 201, "{} RssSync: {} {:.300}", app.name, r.status, r.body);
    let id = r.json()["id"].as_u64().expect("command id");
    let started = Instant::now();
    let c = loop {
        let c = api(&app.url(""), &app.key, "GET", &format!("/api/v3/command/{id}"), None).json();
        if matches!(c["status"].as_str(), Some("completed" | "failed" | "aborted" | "cancelled" | "orphaned")) {
            break c;
        }
        assert!(started.elapsed() < Duration::from_secs(120), "{} RssSync still {} after 120 s", app.name, c["status"]);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(c["status"], "completed", "{} RssSync through {}: {c}", app.name, side.sut.name);
    // The API gives `started` and `ended` to the whole second; `duration` is exact. The command
    // starts as it is queued (no other command runs), so the app's answer to the POST stands
    // for its start in the split against the mock's times.
    let duration_us = c["duration"].as_str().and_then(timespan_us).unwrap_or_else(|| panic!("{} RssSync: no duration in {c}", app.name));
    let start_us = r.done_us;
    let end_us = start_us + duration_us;
    let (site_requests, misrouted, slowest_site, first, last) = site_span(mark, sites);
    // "RSS Sync Completed. Reports found: 532, Reports grabbed: 0": the command's last message
    // (the app's debug log rotates every 1 MB, several times a minute here).
    let found = c["message"]
        .as_str()
        .and_then(|m| m.split_once("Reports found: ")?.1.split(|ch: char| !ch.is_ascii_digit()).next()?.parse().ok())
        .unwrap_or_else(|| panic!("{} RssSync through {}: no report count in {c}", app.name, side.sut.name));
    let sample = Sample {
        ms: duration_us as f64 / 1e3,
        items: found,
        complete: found == want && misrouted.is_none(),
        site_requests,
        slowest_site,
        before_sites: first.saturating_sub(start_us) as f64 / 1e3,
        after_sites: end_us.saturating_sub(last) as f64 / 1e3,
    };
    (sample, misrouted)
}

fn p50(v: impl Iterator<Item = f64>) -> f64 {
    let v: Vec<f64> = v.collect();
    (percentile(&v, 50.0) * 100.0).round() / 100.0
}

fn extra(samples: &[Sample], others: (u64, f64), more: Value) -> Value {
    let mut items: Vec<usize> = samples.iter().map(|s| s.items).collect();
    items.dedup();
    let mut site_requests: Vec<usize> = samples.iter().map(|s| s.site_requests).collect();
    site_requests.sort_unstable();
    site_requests.dedup();
    let mut e = json!({
        "items": items,
        "incomplete_answers": samples.iter().filter(|s| !s.complete).count(),
        "site_requests": site_requests,
        "slowest_site_p50": p50(samples.iter().map(|s| s.slowest_site)),
        "before_first_site_p50": p50(samples.iter().map(|s| s.before_sites)),
        "after_last_site_p50": p50(samples.iter().map(|s| s.after_sites)),
        "after_last_site_p90": (percentile(&samples.iter().map(|s| s.after_sites).collect::<Vec<_>>(), 90.0) * 100.0).round() / 100.0,
        "others_cpu_ms": others.0,
        "others_cores": (others.1 * 100.0).round() / 100.0,
    });
    if let (Some(o), Some(m)) = (e.as_object_mut(), more.as_object()) {
        o.extend(m.clone());
    }
    e
}

/// Rows of one app for both managers; returns false if a check failed.
fn bench_app(name: &'static str, sites: &[Site], managers: [&Sut; 2], runs: &mut [Run; 2]) -> bool {
    let app = start_seeded(name, &rig::run_dir().join("arr-bench").join(name));
    let (unit, cats, ids) = if name == "sonarr" { ("episodeId", [5000], [1, 2]) } else { ("movieId", [2000], [1, 2]) };
    let listed = api(&app.url(""), &app.key, "GET", if name == "sonarr" { "/api/v3/series" } else { "/api/v3/movie" }, None).json();
    let titles: Vec<&str> = listed.as_array().map(|a| a.iter().filter_map(|s| s["title"].as_str()).collect()).unwrap_or_default();
    assert_eq!(titles.len(), 2, "{name} does not list the two seeded items: {listed:.300}");
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let sides: Vec<Side> = managers
        .iter()
        .zip(ids)
        .map(|(m, n)| {
            let tag = n;
            let app_ids = add_indexers(&app, &schema, m, tag, sites, &cats);
            // Sonarr: series n's searched episode is S01E(n+1) (episode ids run 1..10, 11..20).
            let query = if name == "sonarr" { format!("{unit}={}", (n - 1) * 10 + n + 1) } else { format!("{unit}={n}") };
            Side { sut: m, tag, app_ids, search_query: query }
        })
        .collect();
    eprintln!("{name}: {} indexers added per manager, tagged; searching {}", sites.len(), titles.join(" and "));

    let mut ok = true;
    let mut last_any: Option<Instant> = None;
    let mut last_end: [Option<Instant>; 2] = [None, None];
    let mut searches: [Vec<Sample>; 2] = [Vec::new(), Vec::new()];
    let mut rejections: [Option<BTreeMap<String, usize>>; 2] = [None, None];
    // Answers that missed releases, warm-up included: dredgr's fail the run, Prowlarr's are recorded.
    let mut incomplete: [Vec<Value>; 2] = [Vec::new(), Vec::new()];
    let want: usize = (0..sites.len()).map(|k| expected(name, TOTALS[k % 5])).sum();
    let started = rig::Load::now();
    let short = std::env::var("F3_TURNS").ok().and_then(|v| v.parse::<usize>().ok());
    for turn in 0..WARM_SEARCHES + short.unwrap_or(SEARCHES) {
        let order = if turn % 2 == 0 { [0, 1] } else { [1, 0] };
        for i in order {
            wait_turn(last_end[i], last_any);
            let (s, releases, short) = search(&app, &sides[i], sites);
            last_end[i] = Some(Instant::now());
            last_any = last_end[i];
            if !s.complete {
                eprintln!("  {} {name} search {turn} through {}: {} of {want} releases; {}", if i == 0 { "!!" } else { "  " }, sides[i].sut.name, s.items, Value::from(short.clone()));
                incomplete[i].push(json!({"turn": turn, "kind": "search", "releases": s.items, "short_sites": short}));
                ok &= sides[i].sut.name != "dredgr";
            }
            if turn >= WARM_SEARCHES {
                searches[i].push(s);
                if s.complete && rejections[i].is_none() {
                    let mut v = BTreeMap::new();
                    for r in &releases {
                        // Digits as `#`: the two searches ask for different episodes (1x2, 1x3).
                        let key = r["rejections"].as_array().map_or(String::new(), |a| {
                            a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" | ")
                        });
                        let key: String = key.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
                        *v.entry(key).or_default() += 1;
                    }
                    rejections[i] = Some(v);
                }
            }
        }
    }
    let search_others = rig::Load::now().others_since(&started);
    let rss_started = rig::Load::now();
    let mut syncs: [Vec<Sample>; 2] = [Vec::new(), Vec::new()];
    for turn in 0..WARM_RSS + short.unwrap_or(RSS_SYNCS) {
        let order = if turn % 2 == 0 { [0, 1] } else { [1, 0] };
        for i in order {
            let (s, misrouted) = rss_sync(&app, &sides, sites, i, last_end[i], last_any, want);
            last_end[i] = Some(Instant::now());
            last_any = last_end[i];
            if !s.complete {
                eprintln!(
                    "  {} {name} RSS sync {turn} through {}: {} of {want} reports; site requests not one: {}",
                    if i == 0 { "!!" } else { "  " },
                    sides[i].sut.name,
                    s.items,
                    misrouted.clone().unwrap_or(Value::Null)
                );
                incomplete[i].push(json!({"turn": turn, "kind": "rss", "reports": s.items, "site_requests_not_one": misrouted}));
                ok &= sides[i].sut.name != "dredgr";
            }
            if turn >= WARM_RSS {
                syncs[i].push(s);
            }
        }
    }
    let rss_others = rig::Load::now().others_since(&rss_started);
    for (others, what) in [(search_others, "searches"), (rss_others, "RSS syncs")] {
        if others.1 > OTHERS_WARN_CORES {
            eprintln!("  !!   {name} {what}: processes outside the rig used {:.2} cores on average; these rows are suspect", others.1);
        }
    }

    // The app's verdicts on a complete answer: the same reasons, as often, through either manager.
    if rejections[0] != rejections[1] {
        eprintln!("  !! {name}: the app's verdicts differ: {:?} against {:?}", rejections[0], rejections[1]);
        ok = false;
    }
    let failures = crate::arr::indexer_failures(&app);
    if !failures.is_empty() {
        eprintln!("  !! indexer failures recorded by {name}: {failures:?}");
        ok = false;
    }
    let (sid, rid, what, rss_what) = if name == "sonarr" {
        ("F3s", "F3sr", "Sonarr interactive episode search", "Sonarr RSS sync")
    } else {
        ("F3r", "F3rr", "Radarr interactive movie search", "Radarr RSS sync")
    };
    let mixed = "20 indexers (10 JSON, 10 HTML) at 60 ms to 1.5 s";
    for (i, run) in runs.iter_mut().enumerate() {
        let verdicts = rejections[i].clone().unwrap_or_default();
        let ms: Vec<f64> = searches[i].iter().map(|s| s.ms).collect();
        run.dist(
            "F",
            sid,
            &format!("{what} (GET /api/v3/release), {mixed}: the app's answer"),
            "ms",
            &ms,
            extra(
                &searches[i],
                search_others,
                json!({
                    "app": format!("{name} {}", app.version),
                    "releases_due": want,
                    "verdicts_first_complete": verdicts,
                    "query": sides[i].search_query,
                    "incomplete_incl_warmup": incomplete[i].iter().filter(|v| v["kind"] == "search").cloned().collect::<Vec<_>>(),
                }),
            ),
        );
        let ms: Vec<f64> = syncs[i].iter().map(|s| s.ms).collect();
        run.dist(
            "F",
            rid,
            &format!("{rss_what} (RssSync command, the app's own duration), {mixed}"),
            "ms",
            &ms,
            extra(
                &syncs[i],
                rss_others,
                json!({
                    "app": format!("{name} {}", app.version),
                    "reports_due": want,
                    "incomplete_incl_warmup": incomplete[i].iter().filter(|v| v["kind"] == "rss").cloned().collect::<Vec<_>>(),
                }),
            ),
        );
    }
    ok
}

pub fn run() -> bool {
    rig::ensure_contained();
    let all = sites();
    let _mock = rig::start_mock();
    for (s, config) in &all {
        set_site(&s.name, config.clone());
    }
    let sites: Vec<Site> = all.into_iter().map(|(s, _)| s).collect();
    let dredgr = start_dredgr(&sites);
    eprintln!("dredgr {} answered /ping after {:.3} s", dredgr.version, dredgr.ready_after.as_secs_f64());
    let prowlarr = start_prowlarr(&sites);
    eprintln!("Prowlarr {} up after {:.1} s; {} indexers added", prowlarr.version, prowlarr.ready_after.as_secs_f64(), sites.len());
    let date = {
        let out = Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let mut runs = [&dredgr, &prowlarr].map(|m| Run {
        date: date.clone(),
        commit: rig::git_commit(),
        system: m.name.to_string(),
        version: m.version.clone(),
        rows: Vec::new(),
        load: None,
        last_others: (0, 0.0),
        tag: String::new(),
    });
    let mut ok = true;
    for name in ["sonarr", "radarr"] {
        ok &= bench_app(name, &sites, [&dredgr, &prowlarr], &mut runs);
    }
    let note = format!(
        "`cargo xtask arr bench` (row F3, D-113): real Sonarr {} and Radarr {} in the rig, one app process at a time, \
         searching through dredgr and Prowlarr alternately (each manager's indexers tagged, one seeded series or movie per tag). \
         {SITES} mock sites, JSON and HTML in turn, latencies {LATENCY_MS:?} ms (two sites each, 10% jitter), releases per site {TOTALS:?} \
         by site number modulo 5. {SEARCHES} timed searches and {RSS_SYNCS} timed RSS syncs per manager and app after {WARM_SEARCHES} and \
         {WARM_RSS} warm-up ones. Search: the app's HTTP answer as its client sees it. RSS: the app's own command duration. \
         `before_first_site`/`after_last_site`: from the start of the operation to the first site request, from the last site \
         answer to the end, as the mock saw them. {}-core machine, nothing pinned to cores.",
        rig::pin("SONARR_VERSION"),
        rig::pin("RADARR_VERSION"),
        rig::cores(),
    );
    if ok && std::env::var_os("F3_NO_LOG").is_some() {
        for run in &runs {
            for row in &run.rows {
                eprintln!("{} {} {}", run.system, row.id, row.extra);
            }
        }
        eprintln!("\nF3_NO_LOG set: nothing appended");
    } else if ok {
        let dir = rig::root().join("bench");
        for run in &runs {
            run.append(&dir, &note);
        }
        eprintln!("\nappended {} rows to bench/LOG.md and bench/log.jsonl", runs.iter().map(|r| r.rows.len()).sum::<usize>());
    } else {
        eprintln!("\narr bench: FAILED (see above); nothing appended");
    }
    ok
}

#[cfg(test)]
mod tests {
    #[test]
    fn dotnet_timespans() {
        assert_eq!(super::timespan_us("00:00:02.6684712"), Some(2_668_471));
        assert_eq!(super::timespan_us("00:01:00"), Some(60_000_000));
        assert_eq!(super::timespan_us("1.02:03:04.5"), Some(((26 * 60 + 3) * 60 + 4) * 1_000_000 + 500_000));
        assert_eq!(super::timespan_us("garbage"), None);
    }
}
