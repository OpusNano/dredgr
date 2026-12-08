//! `cargo xtask arr`: real Sonarr and Radarr against dredgr and Prowlarr, inside the rig.
//!
//! Starts the mock with one JSON and one HTML bench site, dredgr and Prowlarr with an indexer
//! for each site, then the pinned Sonarr and Radarr on fresh data directories. Each app gets one
//! Torznab indexer per manager and site through its own API (`POST /api/v3/indexer`, which runs
//! the app's indexer Test), then one RSS sync. Prints per app and manager: whether the Test
//! passed and how long the add took, the requests each manager received from the app, and what
//! the app made of the RSS answers (from its log). Nothing is written to the bench log or `verify/`.
//!
//! Then grabs: the apps start on the seeded databases (`arr_bench::start_seeded`), so
//! they have a series or movie to search, and get the built-in Torrent Blackhole download client,
//! which writes each grabbed `.torrent` into a folder of the run directory. Per manager the app
//! searches interactively and grabs one release of each indexer (`POST /api/v3/release`, as its
//! UI does); the file it wrote must be the mock's torrent for that release, byte for byte, and
//! the mock must have seen exactly one request for it, at the release's own site.
//!
//! Then a magnet grab: both managers get a Generic Torznab indexer at a fixed page
//! whose release has a file and a magnet, with prefer magnet on; the app (its blackhole saving
//! magnet files) grabs it, and must write the magnet, the site not asked.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::http::{self, Reply};
use crate::rig::{self, Arr, Sut};

/// One mock site and the indexer both managers have for it (same id in both).
pub(crate) struct Site {
    pub kind: &'static str,
    pub name: String,
    pub url: String,
    pub id: u64,
}

pub(crate) fn sites() -> Vec<Site> {
    ["json", "html"]
        .iter()
        .enumerate()
        .map(|(n, &kind)| {
            let name = format!("arr{kind}");
            let url = rig::Range::Arr.site_url(n + 1, &name);
            Site { kind, name, url, id: n as u64 + 1 }
        })
        .collect()
}

pub(crate) fn api(base: &str, key: &str, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(
        method,
        &format!("{base}{path}"),
        &[("X-Api-Key", key), ("Content-Type", "application/json")],
        body,
        120,
    )
    .unwrap_or_else(|e| panic!("{method} {base}{path}: {e}"))
}

pub(crate) fn start_dredgr(sites: &[Site]) -> Sut {
    let dir = rig::run_dir().join("arr/dredgr");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dredgr dir");
    let indexers: Vec<Value> = sites
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "definition": rig::root().join(format!("rig/defs/dredgrbench{}.yml", s.kind)),
                "base_url": s.url,
            })
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "arrkey0123456789abcdef01",
        "data_dir": dir.join("data"),
        "definitions_url": "",
        "indexers": indexers,
    });
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write dredgr config");
    rig::start_dredgr_at(&rig::dredgr_bin(), &path, "arr-dredgr.log")
}

pub(crate) fn start_prowlarr(sites: &[Site]) -> Sut {
    start_prowlarr_with(sites, &[])
}

/// [`start_prowlarr`], with `extra` rig definitions (name, the one site link it gets) among
/// Prowlarr's custom ones; their indexers are the caller's to add.
pub(crate) fn start_prowlarr_with(sites: &[Site], extra: &[(&str, &str)]) -> Sut {
    let data = rig::run_dir().join("arr/prowlarr");
    let _ = std::fs::remove_dir_all(&data);
    let defs = data.join("Definitions/Custom");
    std::fs::create_dir_all(&defs).expect("custom definitions dir");
    // Each bench definition with one link per site of its kind (Prowlarr's base URL setting
    // must be one of them).
    let mut files: Vec<(String, String)> = ["json", "html"]
        .iter()
        .map(|kind| {
            (
                format!("dredgrbench{kind}"),
                sites.iter().filter(|s| s.kind == *kind).map(|s| format!("  - {}\n", s.url)).collect(),
            )
        })
        .collect();
    files.extend(extra.iter().map(|(def, url)| (def.to_string(), format!("  - {url}\n"))));
    for (def, links) in files {
        if links.is_empty() {
            continue;
        }
        let name = format!("{def}.yml");
        let template = std::fs::read_to_string(rig::root().join("rig/defs").join(&name)).expect("rig definition");
        let text: String = template
            .lines()
            .map(|l| if l.starts_with("  - http://127.0.0.1:") { links.clone() } else { format!("{l}\n") })
            .collect();
        assert!(text.contains(&links), "{name}: no link line to replace");
        std::fs::write(defs.join(&name), text).expect("write definition");
    }
    let sut: Sut = rig::start_prowlarr_at(&data).into();
    let base = rig::prowlarr_url("");
    let schema =
        api(&base, &sut.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    for s in sites {
        let def = format!("dredgrbench{}", s.kind);
        let mut item = schema
            .iter()
            .find(|i| i["definitionName"] == def.as_str())
            .unwrap_or_else(|| panic!("{def} not in Prowlarr's schema"))
            .clone();
        item["enable"] = json!(true);
        item["appProfileId"] = json!(1);
        item["priority"] = json!(25);
        item["name"] = json!(s.name);
        for field in item["fields"].as_array_mut().expect("fields") {
            if field["name"] == "baseUrl" {
                field["value"] = json!(s.url);
            }
        }
        let r = api(&base, &sut.key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        assert_eq!(r.status, 201, "Prowlarr: adding {} failed: {} {:.400}", s.name, r.status, r.body);
        assert_eq!(r.json()["id"].as_u64(), Some(s.id), "Prowlarr gave {} another id", s.name);
    }
    sut
}

pub(crate) struct Added {
    pub manager: &'static str,
    pub status: u16,
    /// The app's id for the new indexer, when it was added.
    pub id: Option<u64>,
    pub took: Duration,
    pub message: String,
}

/// Add a Torznab indexer to the app, pointing at this manager's indexer for the site. The app
/// runs its Test on add; a 201 means it passed.
pub(crate) fn add_to_app(app: &Arr, schema: &[Value], manager: &Sut, s: &Site, categories: Option<&[u32]>) -> Added {
    let mut item =
        schema.iter().find(|i| i["implementation"] == "Torznab").expect("Torznab in the app's schema").clone();
    let label = if categories.is_some() { "" } else { " default-cats" };
    item["name"] = json!(format!("{} {}{label}", manager.name, s.kind));
    item["enableRss"] = json!(true);
    item["enableAutomaticSearch"] = json!(true);
    item["enableInteractiveSearch"] = json!(true);
    item["priority"] = json!(25);
    // As Prowlarr's app sync writes it: the manager's per-indexer base, `/api` as the path.
    let base_url = format!("{}/{}/", manager.base, s.id);
    for field in item["fields"].as_array_mut().expect("fields") {
        match field["name"].as_str() {
            Some("baseUrl") => field["value"] = json!(base_url),
            Some("apiPath") => field["value"] = json!("/api"),
            Some("apiKey") => field["value"] = json!(manager.key),
            Some("categories") if categories.is_some() => field["value"] = json!(categories),
            _ => {}
        }
    }
    let started = Instant::now();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/indexer", Some(&item.to_string()));
    let took = started.elapsed();
    let message = if r.status == 201 {
        String::new()
    } else {
        r.json().as_array().map_or_else(
            || format!("{:.300}", r.body),
            |errs| errs.iter().filter_map(|e| e["errorMessage"].as_str()).collect::<Vec<_>>().join(" | "),
        )
    };
    let id = if r.status == 201 { r.json()["id"].as_u64() } else { None };
    Added { manager: manager.name, id, status: r.status, took, message }
}

/// Run an app command (`RssSync`) and wait for it to finish; its wall time and final status.
pub(crate) fn command(app: &Arr, name: &str) -> (Duration, String) {
    let started = Instant::now();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/command", Some(&json!({"name": name}).to_string()));
    assert_eq!(r.status, 201, "{} {name}: {} {:.300}", app.name, r.status, r.body);
    let id = r.json()["id"].as_u64().expect("command id");
    loop {
        let c = api(&app.url(""), &app.key, "GET", &format!("/api/v3/command/{id}"), None).json();
        let status = c["status"].as_str().unwrap_or("").to_string();
        if matches!(status.as_str(), "completed" | "failed" | "aborted" | "cancelled" | "orphaned") {
            return (started.elapsed(), status);
        }
        assert!(started.elapsed() < Duration::from_secs(300), "{} {name} still {status} after 300 s", app.name);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A place in the app's debug log: the file (its inode) and the byte.
#[derive(Clone, Copy)]
pub(crate) struct LogMark {
    ino: u64,
    len: u64,
}

/// The app's debug log (its data directory's `logs/`) from `from` on. The app rolls the file
/// over at 1 MB (renamed to `.0`, a new one started): then the rest of the rolled file and the
/// whole new one.
pub(crate) fn app_log(app: &Arr, from: LogMark) -> String {
    use std::os::unix::fs::MetadataExt as _;
    let read = |p: &Path, at: u64| {
        let text = std::fs::read(p).unwrap_or_default();
        String::from_utf8_lossy(&text[(at as usize).min(text.len())..]).into_owned()
    };
    let path = app_log_path(app);
    if std::fs::metadata(&path).is_ok_and(|m| m.ino() == from.ino) {
        return read(&path, from.len);
    }
    let rolled = path.with_file_name(format!("{}.debug.0.txt", app.name));
    let older = if std::fs::metadata(&rolled).is_ok_and(|m| m.ino() == from.ino) {
        read(&rolled, from.len)
    } else {
        String::new()
    };
    older + &read(&path, 0)
}

fn app_log_path(app: &Arr) -> PathBuf {
    app.data.join(format!("logs/{}.debug.txt", app.name))
}

pub(crate) fn app_log_len(app: &Arr) -> LogMark {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(app_log_path(app)).map_or(LogMark { ino: 0, len: 0 }, |m| LogMark { ino: m.ino(), len: m.len() })
}

/// The indexers the app holds as failing: its `IndexerStatus` rows with an escalation or a
/// back-off (`ProviderId`, level, until), read from its database. Neither Sonarr 4 nor Radarr 6
/// serves `/api/v3/indexerstatus` (both answer 404).
pub(crate) fn indexer_failures(app: &Arr) -> Vec<String> {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("the app's database");
    let mut q = db.prepare("SELECT ProviderId, EscalationLevel, DisabledTill FROM IndexerStatus WHERE EscalationLevel > 0 OR DisabledTill IS NOT NULL").expect("IndexerStatus");
    q.query_map([], |r| {
        Ok(format!(
            "indexer {}: escalation {}, disabled till {:?}",
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<String>>(2)?
        ))
    })
    .expect("IndexerStatus rows")
    .collect::<Result<_, _>>()
    .expect("IndexerStatus row")
}

pub(crate) struct Sync {
    pub status: String,
    pub took: Duration,
    /// "Found N reports" in the app's log: the releases it parsed from every indexer's answer.
    pub found: Option<u64>,
    /// Requests the app sent to the manager ("Downloading Feed" lines, API key removed by the app).
    pub requests: Vec<String>,
    pub site_hits: usize,
}

pub(crate) fn rss_sync(app: &Arr) -> Sync {
    let from = app_log_len(app);
    let mark = log_mark();
    let (took, status) = command(app, "RssSync");
    let site_hits = mock_log_since(mark).len();
    let log = app_log(app, from);
    let found = log.lines().find_map(|l| l.split_once("|Found ")?.1.strip_suffix(" reports")?.parse().ok());
    let requests = log.lines().filter_map(|l| l.split_once("|Downloading Feed ").map(|(_, u)| u.to_string())).collect();
    for l in log.lines().filter(|l| l.contains("|Warn|") || l.contains("|Error|")) {
        eprintln!("    log {}", l.get(..240).unwrap_or(l));
    }
    Sync { status, took, found, requests, site_hits }
}

/// The app's Torrent Blackhole download client, writing grabbed torrents into `folder` (its watch
/// folder, for finished downloads, stays empty). The app tests it on add.
pub(crate) fn add_blackhole(app: &Arr, folder: &Path) {
    let watch = folder.with_extension("watch");
    for d in [folder, &watch] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).expect("blackhole folder");
    }
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/downloadclient/schema", None).json();
    let mut item = schema
        .as_array()
        .and_then(|a| a.iter().find(|i| i["implementation"] == "TorrentBlackhole"))
        .expect("TorrentBlackhole in the app's download client schema")
        .clone();
    item["name"] = json!("blackhole");
    item["enable"] = json!(true);
    for field in item["fields"].as_array_mut().expect("fields") {
        match field["name"].as_str() {
            Some("torrentFolder") => field["value"] = json!(folder),
            Some("watchFolder") => field["value"] = json!(watch),
            Some("saveMagnetFiles") => field["value"] = json!(true),
            Some("magnetFileExtension") => field["value"] = json!(".magnet"),
            _ => {}
        }
    }
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/downloadclient", Some(&item.to_string()));
    assert_eq!(r.status, 201, "{}: adding the Torrent Blackhole failed: {} {:.400}", app.name, r.status, r.body);
}

/// The mock's release id in a release's details link (`.../details/7` or `details.php?id=7`).
pub(crate) fn release_id(info_url: &str) -> Option<u64> {
    let tail = info_url
        .rsplit_once("details/")
        .map(|(_, t)| t)
        .or_else(|| info_url.rsplit_once("details.php?id=").map(|(_, t)| t))?;
    tail.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[derive(Debug, PartialEq)]
pub(crate) struct Grabbed {
    pub site: String,
    pub file: Option<(String, usize)>,
    pub ok: bool,
}

/// The app's interactive search for its first seeded series' episode (Sonarr: series 1, S01E02,
/// episode id 2) or its first movie (Radarr), then one grab per site from the app's indexer for
/// it (`app_ids`, in site order). Each grab's checks: the app's answer, one request at the mock
/// for exactly that release at that site, one file in `folder` equal to the mock's torrent
/// (fetched straight from the mock afterwards) and of the size the site serves.
pub(crate) fn grabs(app: &Arr, m: &Sut, sites: &[Site], app_ids: &[u64], folder: &Path) -> Vec<Grabbed> {
    let (target, query) = if app.name == "sonarr" { ("episodeId", 2) } else { ("movieId", 1) };
    let started = Instant::now();
    let r = http::request(
        "GET",
        &app.url(&format!("/api/v3/release?{target}={query}")),
        &[("X-Api-Key", &app.key)],
        None,
        120,
    )
    .unwrap_or_else(|e| panic!("{} search through {}: {e}", app.name, m.name));
    assert_eq!(r.status, 200, "{} search through {}: {} {:.300}", app.name, m.name, r.status, r.body);
    let releases = r.json().as_array().cloned().unwrap_or_default();
    eprintln!(
        "  search ({target}={query}) through {}: {} releases in {:.1} ms",
        m.name,
        releases.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    let mut out = Vec::new();
    for (s, &app_id) in sites.iter().zip(app_ids) {
        // Sonarr: the release of the searched episode (the others are other series'); Radarr: none
        // is the seeded movie, so the first by title, grabbed for it by `movieId`.
        let pick = releases
            .iter()
            .filter(|r| r["indexerId"].as_u64() == Some(app_id))
            .filter(|r| {
                app.name != "sonarr" || r["title"].as_str().is_some_and(|t| t.starts_with("Mock.Release.0002.S01E02."))
            })
            .min_by_key(|r| r["title"].as_str().unwrap_or("").to_string());
        let Some(pick) = pick else {
            eprintln!("  grab {:8} {:4}: FAILED, no release to grab from the app's indexer {app_id}", m.name, s.kind);
            out.push(Grabbed { site: s.name.clone(), file: None, ok: false });
            continue;
        };
        let title = pick["title"].as_str().unwrap_or("");
        let id =
            pick["infoUrl"].as_str().and_then(release_id).unwrap_or_else(|| panic!("no release id in {pick:.300}"));
        let rest = if s.kind == "json" { format!("download/{id}.torrent") } else { format!("download.php?id={id}") };
        for e in std::fs::read_dir(folder).expect("blackhole folder") {
            std::fs::remove_file(e.expect("entry").path()).expect("empty the blackhole folder");
        }
        let body = json!({"guid": pick["guid"], "indexerId": app_id, target: query});
        let mark = log_mark();
        let started = Instant::now();
        let r = api(&app.url(""), &app.key, "POST", "/api/v3/release", Some(&body.to_string()));
        let took = started.elapsed();
        let hits = mock_log_since(mark);
        let files: Vec<PathBuf> =
            std::fs::read_dir(folder).expect("blackhole folder").map(|e| e.expect("entry").path()).collect();
        let (status, want) = http::get_bytes(&format!("{}{rest}", s.url), 10)
            .map(|(r, b)| (r.status, b))
            .unwrap_or_else(|e| panic!("the mock's torrent: {e}"));
        assert_eq!(status, 200, "the mock's torrent {}{rest}", s.url);
        let mut problems = Vec::new();
        if r.status != 200 {
            problems.push(format!("the app answered {} {:.300}", r.status, r.body));
        }
        let asked: Vec<String> = hits
            .iter()
            .map(|e| {
                format!("{} {} -> {}", e["site"].as_str().unwrap_or("?"), e["uri"].as_str().unwrap_or("?"), e["status"])
            })
            .collect();
        let due = format!("{} /site/{}/{rest} -> 200", s.name, s.name);
        if asked != [due.clone()] {
            problems.push(format!("the mock saw {asked:?}, due [{due}]"));
        }
        let file = match files.as_slice() {
            [f] => {
                let bytes = std::fs::read(f).expect("grabbed file");
                if bytes != want {
                    problems.push(format!(
                        "the file ({} bytes) is not the mock's torrent ({} bytes)",
                        bytes.len(),
                        want.len()
                    ));
                }
                if bytes.len() != GRAB_BYTES {
                    problems.push(format!("{} bytes, the site serves {GRAB_BYTES}", bytes.len()));
                }
                Some((f.file_name().unwrap_or_default().to_string_lossy().into_owned(), bytes.len()))
            }
            _ => {
                problems.push(format!("{} files in the blackhole folder, due 1", files.len()));
                None
            }
        };
        let accept = hits
            .first()
            .and_then(|e| e["headers"].as_array()?.iter().find(|h| h[0] == "accept")?[1].as_str().map(str::to_string));
        eprintln!(
            "  grab {:8} {:4} {title} (release {id}): {} in {:.1} ms{}; upstream Accept {}",
            m.name,
            s.kind,
            r.status,
            took.as_secs_f64() * 1e3,
            file.as_ref().map(|(n, len)| format!(", wrote {n} ({len} bytes)")).unwrap_or_default(),
            accept.as_deref().unwrap_or("(none)"),
        );
        for p in &problems {
            eprintln!("    FAILED: {p}");
        }
        out.push(Grabbed { site: s.name.clone(), file, ok: problems.is_empty() });
    }
    out
}

/// The Generic Torznab site of the magnet grab: indexer 3 in both managers, prefer magnet on.
fn magnet_site() -> Site {
    let name = "arrmagnet".to_string();
    Site { kind: "magnet", url: rig::Range::Arr.site_url(3, &name), name, id: 3 }
}

const MAGNET: &str = "magnet:?xt=urn:btih:0202020202020202020202020202020202020202&dn=Mock.Release.0002.S01E02";

/// The magnet site's page: one release in the TV and the movie category, with a file (also
/// served) and a magnet.
fn magnet_page(url: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><title>magnet</title>
<item><title>Mock.Release.0002.S01E02.Magnet.1080p.WEB.h264-GRP</title><guid>{url}details/2</guid><comments>{url}details/2</comments>
<pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><size>{GRAB_BYTES}</size>
<enclosure url="{url}dl/2.torrent" length="{GRAB_BYTES}" type="application/x-bittorrent"/>
<torznab:attr name="category" value="5000"/><torznab:attr name="category" value="2000"/>
<torznab:attr name="seeders" value="10"/><torznab:attr name="magneturl" value="{}"/></item>
</channel></rss>"#,
        MAGNET.replace('&', "&amp;")
    )
}

/// Indexer 3 in both managers: the magnet site, prefer magnet on.
fn add_magnet_indexer(dredgr: &Sut, prowlarr: &Sut, s: &Site) {
    use crate::compare_newznab::{RSS, answer, page};
    let routes = json!([{"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page("tzcaps-all.xml")}, {"path": "dl/2.torrent", "content_type": "application/x-bittorrent", "body": "d4:infod6:lengthi1e4:name1:a12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee"}]);
    set_site(
        &s.name,
        json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": answer(200, RSS, &magnet_page(&s.url))}),
    );
    let body = json!({"name": s.name, "kind": "torznab", "baseUrl": s.url, "torrent": {"preferMagnetUrl": true}});
    let r = api(&dredgr.base, &dredgr.key, "POST", "/dredgr/v1/indexers?forceSave=true", Some(&body.to_string()));
    assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(s.id)), "dredgr: adding {}: {:.400}", s.name, r.body);
    let base = rig::prowlarr_url("");
    let schema = api(&base, &prowlarr.key, "GET", "/api/v1/indexer/schema", None)
        .json()
        .as_array()
        .cloned()
        .expect("schema array");
    let mut item =
        crate::compare_newznab::generic_item(&schema, "Torznab", &s.name, s.url.trim_end_matches('/'), None, None);
    crate::compare_sync::set_field(&mut item, "torrentBaseSettings.preferMagnetUrl", json!(true));
    let r = api(&base, &prowlarr.key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(s.id)), "Prowlarr: adding {}: {:.400}", s.name, r.body);
}

/// The magnet grab through one manager: the app's indexer for the magnet site added, its search,
/// the release grabbed; the app must answer 200 and write the magnet into one `.magnet` file,
/// and the site must not be asked for the file. The app's indexer is deleted again.
fn magnet_grab(app: &Arr, m: &Sut, schema: &[Value], s: &Site, own: &[u32], folder: &Path) -> bool {
    let a = add_to_app(app, schema, m, s, Some(own));
    if a.status != 201 {
        eprintln!("  magnet {:8}: FAILED, the app refused the indexer: {} {}", m.name, a.status, a.message);
        return false;
    }
    let app_id = a.id.expect("the app's id");
    let (target, query) = if app.name == "sonarr" { ("episodeId", 2) } else { ("movieId", 1) };
    std::thread::sleep(Duration::from_millis(2100));
    let r = http::request(
        "GET",
        &app.url(&format!("/api/v3/release?{target}={query}")),
        &[("X-Api-Key", &app.key)],
        None,
        120,
    )
    .unwrap_or_else(|e| panic!("{} search: {e}", app.name));
    let pick = r.json().as_array().and_then(|l| l.iter().find(|r| r["indexerId"].as_u64() == Some(app_id)).cloned());
    let mut problems = Vec::new();
    if let Some(pick) = pick {
        for e in std::fs::read_dir(folder).expect("blackhole folder") {
            std::fs::remove_file(e.expect("entry").path()).expect("empty the blackhole folder");
        }
        let mark = log_mark();
        let r = api(
            &app.url(""),
            &app.key,
            "POST",
            "/api/v3/release",
            Some(&json!({"guid": pick["guid"], "indexerId": app_id, target: query}).to_string()),
        );
        if r.status != 200 {
            problems.push(format!("the app answered {} {:.300}", r.status, r.body));
        }
        let asked: Vec<Value> = mock_log_since(mark).into_iter().filter(|e| e["site"] == s.name.as_str()).collect();
        if !asked.is_empty() {
            problems.push(format!("the site was asked {} time(s)", asked.len()));
        }
        let files: Vec<PathBuf> =
            std::fs::read_dir(folder).expect("blackhole folder").map(|e| e.expect("entry").path()).collect();
        match files.as_slice() {
            [f] if f.extension().is_some_and(|e| e == "magnet") => {
                let text = std::fs::read_to_string(f).expect("magnet file");
                if text.trim() != MAGNET {
                    problems.push(format!("the magnet file holds {text:?}"));
                }
            }
            other => problems.push(format!("the blackhole folder holds {other:?}, due one .magnet file")),
        }
    } else {
        problems.push("no release from the app's indexer for the magnet site".into());
    }
    eprintln!(
        "  magnet {:8}: {}",
        m.name,
        if problems.is_empty() {
            "the app wrote the magnet; the site was not asked".to_string()
        } else {
            format!("FAILED: {}", problems.join("; "))
        }
    );
    let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{app_id}"), None);
    assert_eq!(r.status, 200, "{}: delete indexer {app_id}: {} {:.200}", app.name, r.status, r.body);
    problems.is_empty()
}

/// The size of every torrent the mock serves here ("50 kB").
pub(crate) const GRAB_BYTES: usize = 51_200;

pub fn run() -> bool {
    rig::ensure_contained();
    let sites = sites();
    let _mock = rig::start_mock();
    for s in &sites {
        set_site(&s.name, json!({"kind": s.kind, "total": 100, "torrent_bytes": GRAB_BYTES}));
    }
    let dredgr = start_dredgr(&sites);
    eprintln!("dredgr {} answered /ping after {:.3} s", dredgr.version, dredgr.ready_after.as_secs_f64());
    let prowlarr = start_prowlarr(&sites);
    eprintln!(
        "Prowlarr {} up after {:.1} s; {} indexers added",
        prowlarr.version,
        prowlarr.ready_after.as_secs_f64(),
        sites.len()
    );
    let magnet = magnet_site();
    add_magnet_indexer(&dredgr, &prowlarr, &magnet);

    let mut ok = true;
    for name in ["sonarr", "radarr"] {
        eprintln!();
        let app = crate::arr_bench::start_seeded(name, &rig::run_dir().join("arr").join(name));
        add_blackhole(&app, &rig::run_dir().join("arr").join(format!("{name}-blackhole")));
        let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None)
            .json()
            .as_array()
            .cloned()
            .expect("schema array");
        let defaults = schema.iter().find(|i| i["implementation"] == "Torznab").and_then(|i| {
            i["fields"].as_array()?.iter().find(|f| f["name"] == "categories").map(|f| f["value"].to_string())
        });
        eprintln!("  the app's default categories: {}", defaults.as_deref().unwrap_or("?"));
        // As Prowlarr's app sync would write them: the indexer's own categories within the
        // app's (the bench definitions map only TV 5000 and Movies 2000).
        let own: &[u32] = if name == "sonarr" { &[5000] } else { &[2000] };
        let mut outcomes: Vec<(u16, u16, Option<u64>, Vec<String>)> = Vec::new();
        let mut grabbed: Vec<Vec<Grabbed>> = Vec::new();
        for m in [&dredgr, &prowlarr] {
            let mut ids = Vec::new();
            let mut statuses = Vec::new();
            for (s, cats) in sites.iter().map(|s| (s, Some(own))).chain(sites.first().map(|s| (s, None))) {
                let mark = log_mark();
                let a = add_to_app(&app, &schema, m, s, cats);
                let hits: Vec<String> =
                    mock_log_since(mark).iter().map(|e| e["uri"].as_str().unwrap_or("").to_string()).collect();
                eprintln!(
                    "  add {:8} {:4}{}: {} in {:6.1} ms{}; site hit {} time(s){}",
                    a.manager,
                    s.kind,
                    if cats.is_some() { "" } else { " (app's default categories)" },
                    a.status,
                    a.took.as_secs_f64() * 1e3,
                    if a.message.is_empty() { String::new() } else { format!(" ({})", a.message) },
                    hits.len(),
                    hits.first().map(|u| format!(": {u}")).unwrap_or_default(),
                );
                statuses.push(a.status);
                if cats.is_some() {
                    ok &= a.status == 201;
                    ids.extend(a.id);
                } else if let Some(id) = a.id {
                    let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
                    assert_eq!(r.status, 200, "{name}: delete indexer {id}: {} {:.200}", r.status, r.body);
                }
            }
            // The app spaces requests to one indexer 2 s apart; the Test just used each.
            std::thread::sleep(Duration::from_millis(2100));
            let sync = rss_sync(&app);
            eprintln!(
                "  RssSync over {}'s indexers: {} in {:.1} ms; {} report(s) found; {} site request(s)",
                m.name,
                sync.status,
                sync.took.as_secs_f64() * 1e3,
                sync.found.map_or("no".into(), |n| n.to_string()),
                sync.site_hits
            );
            for r in &sync.requests {
                eprintln!("    {r}");
            }
            ok &= sync.status == "completed" && sync.found.is_some_and(|n| n > 0) && sync.site_hits == sites.len();
            let g = grabs(&app, m, &sites, &ids, &rig::run_dir().join("arr").join(format!("{name}-blackhole")));
            ok &= g.len() == sites.len() && g.iter().all(|g| g.ok);
            grabbed.push(g);
            ok &= magnet_grab(
                &app,
                m,
                &schema,
                &magnet,
                own,
                &rig::run_dir().join("arr").join(format!("{name}-blackhole")),
            );
            let failures = indexer_failures(&app);
            if !failures.is_empty() {
                eprintln!("  indexer failures recorded by {name}: {failures:?}");
                ok = false;
            }
            for id in ids {
                let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
                assert_eq!(r.status, 200, "{name}: delete indexer {id}: {} {:.200}", r.status, r.body);
            }
            let requests = sync.requests.iter().map(|u| u.replace(&m.base, "{manager}")).collect();
            outcomes.push((statuses[0], statuses[statuses.len() - 1], sync.found, requests));
        }
        let (d, p) = (&outcomes[0], &outcomes[1]);
        if d.1 != p.1 {
            eprintln!("  DIFFERENT: with the app's default categories dredgr's Test gave {}, Prowlarr's {}", d.1, p.1);
            ok = false;
        }
        if d.2 != p.2 {
            eprintln!("  DIFFERENT: {name} found {:?} reports through dredgr, {:?} through Prowlarr", d.2, p.2);
            ok = false;
        }
        if d.3 != p.3 {
            eprintln!("  DIFFERENT requests: dredgr {:?}, Prowlarr {:?}", d.3, p.3);
            ok = false;
        }
        if grabbed[0] != grabbed[1] {
            eprintln!("  DIFFERENT grabs: dredgr {:?}, Prowlarr {:?}", grabbed[0], grabbed[1]);
            ok = false;
        }
    }
    eprintln!(
        "\narr: {}",
        if ok {
            "every Test passed, every RSS sync completed, every grab wrote the mock's torrent (the magnet grab its magnet), dredgr and Prowlarr gave each app the same"
        } else {
            "FAILED (see above)"
        }
    );
    ok
}
