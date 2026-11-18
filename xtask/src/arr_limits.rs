//! `cargo xt arr limits`: what real Sonarr 4 does at an indexer's query and grab limits, through
//! dredgr and through Prowlarr (SY-e2, D-186; Prowlarr's rule: D-185).
//!
//! One Generic Torznab site (two releases of the seeded episode, each with a torrent file) as
//! indexer 1 in both managers, query limit 2 and grab limit 1 an hour. Per manager, Sonarr
//! (on F3's seeded database, its Torrent Blackhole client) adds the indexer (its Test: query 1),
//! searches the episode interactively (query 2), grabs both releases (the second past the grab
//! limit), searches again and runs an RSS sync (past the query limit). Recorded per step: what
//! Sonarr answered, the releases it got, the files it wrote, the requests it sent the manager
//! and the site's, and the back-off Sonarr gave the indexer (`/api/v3/indexerstatus`). The two
//! managers' records must be equal (the back-off's end to 15 s). Nothing is written to
//! `verify/` or `bench/`; loopback only, inside the rig namespace (~1.5 min).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::arr::{LogMark, add_blackhole, add_to_app, api, app_log, app_log_len, start_dredgr, start_prowlarr};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_newznab::{RSS, answer, page};
use crate::rig::{self, Arr, Sut};

const SITE: &str = "arrlim";
const QUERY_LIMIT: u64 = 2;
const GRAB_LIMIT: u64 = 1;
pub(crate) const TORRENT: &str = "d4:infod6:lengthi1e4:name1:a12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

fn site_url() -> String {
    format!("http://127.0.12.4:{}/site/{SITE}/", rig::MOCK_PORT)
}

/// Two releases of the seeded episode (Sonarr's episode 2), each with its torrent file.
pub(crate) fn site_page(url: &str) -> String {
    let item = |n: u32, q: &str| {
        format!(
            r#"<item><title>Mock.Release.0002.S01E02.Limit.{q}.WEB.h264-GRP</title><guid>{url}details/{n}</guid><comments>{url}details/{n}</comments>
<pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><size>{}</size>
<enclosure url="{url}dl/{n}.torrent" length="{}" type="application/x-bittorrent"/>
<torznab:attr name="category" value="5000"/><torznab:attr name="seeders" value="10"/></item>"#,
            TORRENT.len(),
            TORRENT.len()
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\"><channel><title>limits</title>\n{}\n{}\n</channel></rss>",
        item(1, "720p"),
        item(2, "1080p")
    )
}

/// Indexer 1 in both managers: the site, query limit 2 and grab limit 1 an hour.
fn add_indexer(dredgr: &Sut, prowlarr: &Sut, url: &str) {
    let routes = json!([
        {"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page("tzcaps-all.xml")},
        {"path": "dl/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
        {"path": "dl/2.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
    ]);
    set_site(SITE, json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": answer(200, RSS, &site_page(url))}));
    let body = json!({"name": SITE, "kind": "torznab", "baseUrl": url, "queryLimit": QUERY_LIMIT, "grabLimit": GRAB_LIMIT, "limitsUnit": "hour"});
    let r = api(&dredgr.base, &dredgr.key, "POST", "/dredgr/v1/indexers?forceSave=true", Some(&body.to_string()));
    assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(1)), "dredgr: adding {SITE}: {:.400}", r.body);
    let base = rig::prowlarr_url("");
    let schema = api(&base, &prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, url.trim_end_matches('/'), None, None);
    crate::compare_sync::set_field(&mut item, "baseSettings.queryLimit", json!(QUERY_LIMIT));
    crate::compare_sync::set_field(&mut item, "baseSettings.grabLimit", json!(GRAB_LIMIT));
    crate::compare_sync::set_field(&mut item, "baseSettings.limitsUnit", json!(crate::compare_limits::HOUR));
    let r = api(&base, &prowlarr.key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(1)), "Prowlarr: adding {SITE}: {:.400}", r.body);
}

/// The requests the app sent the manager since byte `from` of its log ("Downloading Feed"), the
/// manager's address and the key taken out; and its warnings and errors.
fn sent(app: &Arr, m: &Sut, from: LogMark) -> (Vec<String>, Vec<String>) {
    let log = app_log(app, from);
    let feed = log.lines().filter_map(|l| l.split_once("|Downloading Feed ").map(|(_, u)| u.replace(&m.base, "{manager}"))).collect();
    let warned = log.lines().filter(|l| l.contains("|Warn|") || l.contains("|Error|")).map(|l| l.split('|').skip(2).collect::<Vec<_>>().join("|").replace(&m.base, "{manager}")).collect();
    (feed, warned)
}

/// The site's requests since `mark`: method and path.
fn site_asked(mark: u64) -> Vec<String> {
    mock_log_since(mark).iter().filter(|e| e["site"] == SITE).map(|e| e["uri"].as_str().unwrap_or("?").to_string()).collect()
}

/// The app's back-off for its indexer `id`: seconds from now until it ends, if any. Sonarr has
/// no API for it (Radarr's `/api/v3/indexerstatus`): read from its database's `IndexerStatus`.
pub(crate) fn backoff(app: &Arr, id: u64) -> Option<i64> {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags, OptionalExtension as _};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY).expect("the app's database");
    let till: Option<String> = db.query_row("SELECT DisabledTill FROM IndexerStatus WHERE ProviderId = ?1", [id as i64], |r| r.get(0)).optional().expect("IndexerStatus").flatten();
    Some(crate::compare_limits::unix_of(&till?)? - dredgr_server::indexer::unix_now())
}

pub(crate) fn files(folder: &Path) -> Vec<PathBuf> {
    let mut f: Vec<PathBuf> = std::fs::read_dir(folder).expect("blackhole folder").map(|e| e.expect("entry").path()).collect();
    f.sort();
    f
}

/// One manager's run: each step's record (compared between managers) and the back-offs.
fn through(app: &Arr, m: &Sut, schema: &[Value], folder: &Path, url: &str) -> (Vec<Value>, Vec<Option<i64>>) {
    for f in files(folder) {
        std::fs::remove_file(f).expect("empty the blackhole folder");
    }
    let mut steps = Vec::new();
    let mut backoffs = Vec::new();
    let site = crate::arr::Site { kind: "limits", name: SITE.into(), url: url.into(), id: 1 };
    let (from, mark) = (app_log_len(app), log_mark());
    let a = add_to_app(app, schema, m, &site, Some(&[5000]));
    let (feed, warned) = sent(app, m, from);
    eprintln!("  {:8} add: {} {}; sent {feed:?}", m.name, a.status, a.message);
    steps.push(json!({"step": "add (the app's Test)", "status": a.status, "message": a.message, "site": site_asked(mark)}));
    let Some(app_id) = a.id else {
        for w in warned {
            eprintln!("    log {w:.300}");
        }
        return (steps, backoffs);
    };
    backoffs.push(backoff(app, app_id));

    let search = |label: &str, steps: &mut Vec<Value>, backoffs: &mut Vec<Option<i64>>| -> Vec<Value> {
        std::thread::sleep(Duration::from_millis(2100));
        let (from, mark) = (app_log_len(app), log_mark());
        let r = crate::http::request("GET", &app.url("/api/v3/release?episodeId=2"), &[("X-Api-Key", &app.key)], None, 120).unwrap_or_else(|e| panic!("search: {e}"));
        let ours: Vec<Value> = serde_json::from_str::<Value>(&r.body).unwrap_or_else(|_| panic!("{label}: {} {:.300}", r.status, r.body)).as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["indexerId"].as_u64() == Some(app_id)).collect();
        let (feed, warned) = sent(app, m, from);
        let titles: Vec<&str> = ours.iter().filter_map(|x| x["title"].as_str()).collect();
        eprintln!("  {:8} {label}: {} with {} release(s) {titles:?}; sent {feed:?}", m.name, r.status, ours.len());
        for w in &warned {
            eprintln!("    log {w:.300}");
        }
        steps.push(json!({"step": label, "status": r.status, "releases": titles, "sent": feed.len(), "site": site_asked(mark), "warned": warned.len()}));
        backoffs.push(backoff(app, app_id));
        ours
    };
    let releases = search("search (query 2)", &mut steps, &mut backoffs);
    let mut sorted = releases.clone();
    sorted.sort_by_key(|r| r["title"].as_str().unwrap_or("").to_string());
    for (n, pick) in sorted.iter().enumerate() {
        let label = if n == 0 { "grab 1 (the limit's last)" } else { "grab 2 (past the grab limit)" };
        let (from, mark) = (app_log_len(app), log_mark());
        let before = files(folder).len();
        let r = api(&app.url(""), &app.key, "POST", "/api/v3/release", Some(&json!({"guid": pick["guid"], "indexerId": app_id, "episodeId": 2}).to_string()));
        let (_, warned) = sent(app, m, from);
        let wrote = files(folder).len() - before;
        let message = if r.status == 200 { String::new() } else { serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["message"].as_str().map(str::to_string)).unwrap_or_else(|| format!("{:.200}", r.body)) };
        eprintln!("  {:8} {label}: {} {message}; wrote {wrote} file(s)", m.name, r.status);
        for w in &warned {
            eprintln!("    log {w:.300}");
        }
        steps.push(json!({"step": label, "status": r.status, "message": message.replace(&m.base, "{manager}"), "wrote": wrote, "site": site_asked(mark)}));
        backoffs.push(backoff(app, app_id));
    }
    search("search again (past the query limit)", &mut steps, &mut backoffs);
    std::thread::sleep(Duration::from_millis(2100));
    let (from, mark) = (app_log_len(app), log_mark());
    let (_, status) = crate::arr::command(app, "RssSync");
    let (feed, warned) = sent(app, m, from);
    eprintln!("  {:8} RssSync: {status}; sent {feed:?}", m.name);
    steps.push(json!({"step": "RSS sync (past the query limit)", "status": status, "sent": feed.len(), "site": site_asked(mark), "warned": warned.len()}));
    backoffs.push(backoff(app, app_id));
    let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{app_id}"), None);
    assert_eq!(r.status, 200, "delete indexer {app_id}: {} {:.200}", r.status, r.body);
    (steps, backoffs)
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let url = site_url();
    let dredgr = start_dredgr(&[]);
    let prowlarr = start_prowlarr(&[]);
    eprintln!("dredgr {} and Prowlarr {} up", dredgr.version, prowlarr.version);
    add_indexer(&dredgr, &prowlarr, &url);
    let app = crate::arr_bench::start_seeded("sonarr", &rig::run_dir().join("arr-limits/sonarr"));
    let folder = rig::run_dir().join("arr-limits/sonarr-blackhole");
    add_blackhole(&app, &folder);
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let (d, d_off) = through(&app, &dredgr, &schema, &folder, &url);
    let (p, p_off) = through(&app, &prowlarr, &schema, &folder, &url);
    let mut ok = d.len() == 6 && d == p;
    for (a, b) in d.iter().zip(&p) {
        if a != b {
            eprintln!("  DIFFERENT: dredgr {a}\n             Prowlarr {b}");
        }
    }
    eprintln!("  the app's back-off after each step (s from now): dredgr {d_off:?}, Prowlarr {p_off:?}");
    let close = d_off.len() == p_off.len() && d_off.iter().zip(&p_off).all(|(a, b)| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= 15,
        (None, None) => true,
        _ => false,
    });
    if !close {
        eprintln!("  DIFFERENT back-offs");
    }
    ok &= close;
    eprintln!("\narr limits: {}", if ok { "Sonarr did the same at dredgr's limits as at Prowlarr's" } else { "FAILED (see above)" });
    ok
}
