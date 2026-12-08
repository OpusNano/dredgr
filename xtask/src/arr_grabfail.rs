//! `cargo xt arr grabfail`: what real Sonarr 4 and Radarr 7 do with each answer an indexer
//! manager can give a grab: whether the app counts it as the indexer's failure
//! (and backs the indexer off), drops the release as gone, or takes the file.
//!
//! No manager in between: each case is a Torznab site on the mock added to the app as its own
//! indexer, whose one release's link answers as the manager would (404, 410, 500, 502, 429 with
//! `Retry-After`, a file that is not a torrent, the torrent itself). The app searches (Sonarr:
//! episode 2 of the seeded series; Radarr: the seeded movie), grabs each case's release into its
//! Torrent Blackhole, and after each grab its `IndexerStatus` row for that indexer is read from
//! its database (Sonarr has no API for it). Written to
//! `verify/golden/<prowlarr>/grab/apps.json` (the apps' versions in it), checked against
//! [`EXPECTED`] here and by `cargo test -p xtask arr_grabfail`. Loopback only, inside the rig
//! namespace.
//!
//! `cargo xt arr grabfail dredgr`: the same sites as Generic Torznab indexers in
//! dredgr (debug server: `DREDGR_BIN`), the apps' indexers on dredgr's feed; what dredgr makes of
//! each site answer and what the apps then do, checked against [`EXPECTED_DREDGR`]
//! (a release gone at the site never fails the indexer, in Sonarr either; a file that is not a
//! torrent does). Nothing written to `verify/`; the record in `.rig/run/arr-grabfail-dredgr.json`.

use serde_json::{Value, json};

use crate::arr::{add_blackhole, api};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_newznab::{RSS, answer, page};
use crate::compare_options::TORRENT;
use crate::rig::{self, Arr};

/// A case: (site, the release link's status, content type, body, extra headers).
pub type Case = (&'static str, u16, &'static str, &'static str, &'static [(&'static str, &'static str)]);

pub const CASES: &[Case] = &[
    ("agfok", 200, "application/x-bittorrent", TORRENT, &[]),
    (
        "agf404",
        404,
        "application/rss+xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"404\" description=\"Release no longer available\" />",
        &[],
    ),
    (
        "agf410",
        410,
        "application/rss+xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"410\" description=\"Download failed\" />",
        &[],
    ),
    (
        "agf500",
        500,
        "application/rss+xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"500\" description=\"Download failed\" />",
        &[],
    ),
    (
        "agf502",
        502,
        "application/rss+xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"900\" description=\"grab failed\" />",
        &[],
    ),
    (
        "agf429",
        429,
        "application/rss+xml",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"429\" description=\"Indexer is disabled\" />",
        &[("Retry-After", "600")],
    ),
    ("agftext", 200, "application/x-bittorrent", "hello", &[]),
];

fn site_url(site: &str) -> String {
    let n = CASES.iter().position(|c| c.0 == site).expect("a case") + 1;
    rig::Range::ArrGrabFail.site_url(n, site)
}

/// The site's feed: one TV release (category 5000) and one movie release (2000), both linking to
/// `dl/1.torrent`, each with a magnet link: with the Torrent Blackhole (it prefers the file)
/// the apps drop a failed file download without a word when the release has no magnet ("trying
/// magnet" with none: the grab reported sent, nothing written, no failure recorded, as their
/// source reads); with one the failure reaches the indexer's status, as
/// it does with clients that take the link straight.
fn feed(url: &str, site: &str) -> String {
    let item = |title: &str, cat: u32, n: u32| {
        format!(
            r#"<item><title>{title}</title><guid>{url}details/{n}</guid><comments>{url}details/{n}</comments>
<pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><size>1000</size>
<enclosure url="{url}dl/1.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="category" value="{cat}"/><torznab:attr name="seeders" value="10"/>
<torznab:attr name="magneturl" value="magnet:?xt=urn:btih:{n:040}&amp;dn=x"/></item>"#
        )
    };
    let tag = site.trim_start_matches("agf");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\"><channel><title>{site}</title>\n{}\n{}\n</channel></rss>",
        item(&format!("Mock.Release.0002.S01E02.Gf{tag}.720p.WEB.h264-GRP"), 5000, 1),
        item(&format!("Mock.Movie.Gf{tag}.2020.720p.WEB.h264-GRP"), 2000, 2)
    )
}

fn set_sites() {
    for &(site, status, ct, body, headers) in CASES {
        let url = site_url(site);
        let routes = json!([
            {"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page("tzcaps-all.xml")},
            {"path": "dl/1.torrent", "status": status, "content_type": ct, "body": body, "headers": headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()},
        ]);
        set_site(
            site,
            json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": answer(200, RSS, &feed(&url, site))}),
        );
    }
}

/// The app's status row for its indexer `id`: escalation level and the back-off's length (s).
fn app_status(app: &Arr, id: u64) -> Value {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags, OptionalExtension as _};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("the app's database");
    let row: Option<(i64, Option<String>, Option<String>)> = db
        .query_row(
            "SELECT EscalationLevel, MostRecentFailure, DisabledTill FROM IndexerStatus WHERE ProviderId = ?1",
            [id as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .expect("IndexerStatus");
    match row {
        None => json!({"failure": false}),
        Some((level, failed, till)) => {
            let secs = |v: &Option<String>| v.as_deref().and_then(crate::compare_limits::unix_of);
            let backoff = match (secs(&till), secs(&failed)) {
                (Some(t), Some(f)) => json!(t - f),
                _ => Value::Null,
            };
            json!({"failure": failed.is_some(), "level": level, "backoff_s": backoff})
        }
    }
}

/// Where the app's indexers point: the sites themselves, or dredgr.
enum Via<'a> {
    Sites,
    Dredgr(&'a rig::Sut),
}

impl Via<'_> {
    /// The app's Torznab base URL and API key for `site`: the site's, or a new dredgr indexer's
    /// for it (one per app: an app's grabs put its indexers into back-off).
    fn indexer(&self, app: &str, site: &str) -> (String, Option<String>) {
        match self {
            Via::Sites => (site_url(site).trim_end_matches('/').to_string(), None),
            Via::Dredgr(d) => {
                let body = json!({"name": format!("{site}-{app}"), "kind": "torznab", "baseUrl": site_url(site)});
                let r = api(&d.base, &d.key, "POST", "/dredgr/v1/indexers?forceSave=true", Some(&body.to_string()));
                assert_eq!(r.status, 201, "dredgr: adding {site}: {:.400}", r.body);
                (format!("{}/{}", d.base, r.json()["id"].as_u64().expect("id")), Some(d.key.clone()))
            }
        }
    }
}

/// The status of the first failed request the app logged for a link under `base` (its
/// `HttpClient` line "HTTP Error - Res: HTTP/1.1 [GET] <url>: 404.NotFound (n bytes)"), if any.
fn first_failure(log: &str, base: &str) -> Option<u64> {
    let under = format!("{base}/");
    log.lines()
        .filter(|l| l.contains("|HTTP Error - Res: ") || l.contains("|HttpClient|HTTP Error - Res: "))
        .filter(|l| l.contains(&under))
        .find_map(|l| l.rsplit(": ").next()?.split('.').next()?.parse().ok())
}

/// One app: every case's indexer added, one search, one grab per case; and the app's version.
fn through(name: &'static str, via: &Via) -> (Vec<Value>, String) {
    let dir = if matches!(via, Via::Sites) { "arr-grabfail" } else { "arr-grabfail-dredgr" };
    let app = crate::arr_bench::start_seeded(name, &rig::run_dir().join(format!("{dir}/{name}")));
    let folder = rig::run_dir().join(format!("{dir}/{name}-blackhole"));
    add_blackhole(&app, &folder);
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None)
        .json()
        .as_array()
        .cloned()
        .expect("schema array");
    let template = schema.iter().find(|i| i["implementation"] == "Torznab").expect("Torznab in the app's schema");
    let cats = if name == "sonarr" { [5000] } else { [2000] };
    let mut ids = Vec::new();
    let mut bases = Vec::new();
    for &(site, ..) in CASES {
        let (base, key) = via.indexer(name, site);
        bases.push(base.clone());
        let mut item = template.clone();
        item["name"] = json!(site);
        item["enableRss"] = json!(false);
        item["enableAutomaticSearch"] = json!(true);
        item["enableInteractiveSearch"] = json!(true);
        item["priority"] = json!(25);
        for field in item["fields"].as_array_mut().expect("fields") {
            match field["name"].as_str() {
                Some("baseUrl") => field["value"] = json!(base),
                Some("apiKey") if key.is_some() => field["value"] = json!(key),
                Some("apiPath") => field["value"] = json!("/api"),
                Some("categories") => field["value"] = json!(cats),
                _ => {}
            }
        }
        let r = api(&app.url(""), &app.key, "POST", "/api/v3/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "{name}: adding {site}: {} {:.400}", r.status, r.body);
        ids.push(r.json()["id"].as_u64().expect("id"));
    }
    let (target, query) = if name == "sonarr" { ("episodeId", 2) } else { ("movieId", 1) };
    let r = crate::http::request(
        "GET",
        &app.url(&format!("/api/v3/release?{target}={query}")),
        &[("X-Api-Key", &app.key)],
        None,
        120,
    )
    .unwrap_or_else(|e| panic!("{name} search: {e}"));
    assert_eq!(r.status, 200, "{name} search: {} {:.300}", r.status, r.body);
    let releases = r.json().as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for ((&(site, status, ..), &id), base) in CASES.iter().zip(&ids).zip(&bases) {
        let pick = releases.iter().filter(|r| r["indexerId"].as_u64() == Some(id)).find(|r| {
            r["title"]
                .as_str()
                .is_some_and(|t| t.starts_with(if name == "sonarr" { "Mock.Release." } else { "Mock.Movie." }))
        });
        let Some(pick) = pick else {
            eprintln!("  {name} {site}: no release from indexer {id}");
            out.push(json!({"app": name, "site": site, "answer": status, "grab": Value::Null}));
            continue;
        };
        for e in std::fs::read_dir(&folder).expect("blackhole folder") {
            std::fs::remove_file(e.expect("entry").path()).expect("empty the blackhole folder");
        }
        let (mark, from) = (log_mark(), crate::arr::app_log_len(&app));
        let r = api(
            &app.url(""),
            &app.key,
            "POST",
            "/api/v3/release",
            Some(&json!({"guid": pick["guid"], "indexerId": id, target: query}).to_string()),
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        let asked = mock_log_since(mark).iter().filter(|e| e["site"] == site).count();
        let wrote = std::fs::read_dir(&folder).expect("blackhole folder").count();
        let message = if r.status == 200 {
            String::new()
        } else {
            serde_json::from_str::<Value>(&r.body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| format!("{:.200}", r.body))
        };
        let st = app_status(&app, id);
        let got = if wrote > 0 { Some(200) } else { first_failure(&crate::arr::app_log(&app, from), base) };
        eprintln!(
            "  {name:6} {site:8} link answers {status}: the app got {got:?}, answered {} {message:.120} | wrote {wrote} | site asked {asked} | status {st}",
            r.status
        );
        out.push(json!({"app": name, "site": site, "answer": status, "got": got, "grab": r.status, "message": message, "wrote": wrote, "asked": asked, "status": st}));
    }
    (out, app.version.clone())
}

/// What each app does with each answer (observed, Sonarr 4.0.20, Radarr 6.4.4 and 7.0.3): (app,
/// site, the app's answer to the grab, whether it records a failure against the indexer). A 404 is "no
/// longer available" for both (no failure; their source: `ReleaseUnavailableException`); Radarr
/// takes a 410 the same way, Sonarr counts it as a failure; every 5xx and a 429 count (the
/// 429's `Retry-After` as the least back-off: 900 s for 600); a file that is not a torrent fails
/// the grab in the app (500 "Invalid torrent file specified") without counting against the
/// indexer.
pub const EXPECTED: &[(&str, &str, u16, bool)] = &[
    ("sonarr", "agfok", 200, false),
    ("sonarr", "agf404", 409, false),
    ("sonarr", "agf410", 409, true),
    ("sonarr", "agf500", 409, true),
    ("sonarr", "agf502", 409, true),
    ("sonarr", "agf429", 409, true),
    ("sonarr", "agftext", 500, false),
    ("radarr", "agfok", 200, false),
    ("radarr", "agf404", 409, false),
    ("radarr", "agf410", 409, false),
    ("radarr", "agf500", 409, true),
    ("radarr", "agf502", 409, true),
    ("radarr", "agf429", 409, true),
    ("radarr", "agftext", 500, false),
];

/// What each app gets from dredgr for each site answer: (site, dredgr's status).
/// A release gone at the site (404 or 410) is 404, which both apps take as "no longer
/// available" without failing the indexer ([`EXPECTED`]'s `agf404`); the site's 5xx and a file
/// that is not a torrent are 500, its 429 is 429, both the indexer's failure in both apps. The
/// site is asked once whatever the app retries (dredgr's back-off answers those). With the
/// Torrent Blackhole and no magnet in the release (neither manager's feed carries one) the apps
/// then drop the failure without recording it (their `TorrentClientBase`, `PreferTorrentFile`):
/// how they react to each status is [`EXPECTED`]'s recording, made with a magnet present.
pub const EXPECTED_DREDGR: &[(&str, u64)] = &[
    ("agfok", 200),
    ("agf404", 404),
    ("agf410", 404),
    ("agf500", 500),
    ("agf502", 500),
    ("agf429", 429),
    ("agftext", 500),
];

/// The cases of a run through dredgr that differ from [`EXPECTED_DREDGR`]: the status the app
/// got, the site asked once, and no failure recorded for a gone release.
pub fn differences_dredgr(found: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    for app in ["sonarr", "radarr"] {
        for &(site, status) in EXPECTED_DREDGR {
            match found.iter().find(|c| c["app"] == app && c["site"] == site) {
                None => out.push(format!("{app} {site}: not run")),
                Some(c)
                    if c["got"].as_u64() != Some(status)
                        || c["asked"].as_u64() != Some(1)
                        || (status == 404 && c["status"]["failure"] != false) =>
                {
                    out.push(format!("{app} {site}: due {status} from dredgr, the site asked once; got {c}"));
                }
                Some(_) => {}
            }
        }
    }
    out
}

/// The cases of `found` that differ from [`EXPECTED`], and expected cases missing from it.
pub fn differences(found: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    for &(app, site, grab, failure) in EXPECTED {
        match found.iter().find(|c| c["app"] == app && c["site"] == site) {
            None => out.push(format!("{app} {site}: not run")),
            Some(c) if c["grab"].as_u64() != Some(grab as u64) || c["status"]["failure"].as_bool() != Some(failure) => {
                out.push(format!("{app} {site}: due grab {grab}, failure {failure}; got {c}"));
            }
            Some(_) => {}
        }
    }
    out
}

/// `cargo xt arr grabfail dredgr`: the apps through dredgr (see the module's comment).
pub fn run_dredgr() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    set_sites();
    let dredgr = crate::arr::start_dredgr(&[]);
    eprintln!("dredgr {} up", dredgr.version);
    let via = Via::Dredgr(&dredgr);
    let (mut all, sonarr) = through("sonarr", &via);
    let (radarr_cases, radarr) = through("radarr", &via);
    all.extend(radarr_cases);
    let diffs = differences_dredgr(&all);
    for d in &diffs {
        eprintln!("  UNEXPECTED: {d}");
    }
    let path = rig::run_dir().join("arr-grabfail-dredgr.json");
    let doc = json!({"sonarr": sonarr, "radarr": radarr, "dredgr": dredgr.version, "cases": all});
    std::fs::write(&path, serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write record");
    let ok = diffs.is_empty();
    eprintln!(
        "\narr grabfail dredgr: {} ({})",
        if ok { "both apps as expected through dredgr" } else { "FAILED (see above)" },
        path.display()
    );
    ok
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    set_sites();
    let (mut all, sonarr) = through("sonarr", &Via::Sites);
    let (radarr_cases, radarr) = through("radarr", &Via::Sites);
    all.extend(radarr_cases);
    let diffs = differences(&all);
    for d in &diffs {
        eprintln!("  UNEXPECTED: {d}");
    }
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/grab"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let doc = json!({"sonarr": sonarr, "radarr": radarr, "cases": all});
    std::fs::write(dir.join("apps.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    let ok = diffs.is_empty();
    eprintln!(
        "\narr grabfail: {} ({})",
        if ok { "both apps as recorded before" } else { "FAILED (see above)" },
        dir.join("apps.json").display()
    );
    ok
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::rig;

    /// The recorded run still says what [`super::EXPECTED`] says (re-record with `cargo xt arr
    /// grabfail` after an app pin change).
    #[test]
    fn the_apps_recorded_answers_are_the_expected_ones() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/grab/apps.json"));
        let doc: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt arr grabfail`", path.display())),
        )
        .expect("json");
        let cases = doc["cases"].as_array().cloned().unwrap_or_default();
        assert_eq!(super::differences(&cases), Vec::<String>::new());
        assert!(
            doc["sonarr"].as_str().is_some_and(|v| v.starts_with("4."))
                && doc["radarr"].as_str().is_some_and(|v| v.starts_with("7.")),
            "{doc:.200}"
        );
    }
}
