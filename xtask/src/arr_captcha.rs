//! `cargo xt arr captcha` (AC-b3b, D-269): the switch from Prowlarr to dredgr with a site whose
//! login shows an image captcha (`rig/defs/dredgrbenchcaptcha.yml`: the bench HTML site behind a
//! NexusPHP-style `form` login, the image on every login page, the login refused without the
//! right answer).
//!
//! Prowlarr gets the indexer as a user adds it (the captcha fetched and answered in the add
//! form), syncs real Sonarr 4 and Radarr 6, and they use it (test, RSS, search, grab) for as long
//! as Prowlarr holds a session. Prowlarr's backup, `dredgr import`, dredgr on Prowlarr's address:
//! the import takes the session Prowlarr's backup holds (AC-b3c, D-270), so across the switch the
//! apps use the site through dredgr with no failure and the site sees no login, as through
//! Prowlarr. Then the site ends the session (another session cookie from then on): dredgr meets
//! the captcha. What must hold until the user answers it: the
//! apps are told the indexer fails (their test fails, their searches record a failure they back
//! off from), never an answer that looks right (no "no releases"); dredgr never submits the login
//! without an answer and shows the captcha at `GET /dredgr/v1/indexers/{id}/captcha`. Then the
//! user answers it there (`POST .../captcha/answer`), and the apps carry on as through Prowlarr:
//! their test, RSS, search and grab compared with Prowlarr's turn.
//!
//! What Prowlarr does with the captcha (whether its add or a later edit leaves it a session, what
//! its backup keeps of the session and the answer) is recorded, not assumed. A record goes to
//! `.rig/run/arr-captcha.json`; nothing to `verify/` or `bench/`. Loopback only, inside the rig
//! namespace; `sqlite3` (F3's seeds).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::{self, add_blackhole, api, rss_sync};
use crate::arr_switch::{Indexer, Kind, compare_turns, entries, indexer_of, prowlarr_backup, use_app};
use crate::arr_sync::{call, settle};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_sync::{self as recorded, Log, PROWLARR_URL, Proxy, set_field};
use crate::rig::{self, Arr};

/// The captcha site, at a loopback address of its own (127.0.15.x is the acceptance runs').
const SITE: (&str, &str) = ("acccap", "127.0.15.6");
/// The site's session cookie, handed out by a login with the right answer.
const COOKIE: &str = "accsid=cap1";
/// The session cookie after the site ended the first session: only a new login gets it.
const COOKIE_LATER: &str = "accsid=cap2";
/// What the captcha image shows: the answer the site takes.
const ANSWER: &str = "ACC7Q";
/// A 1x1 GIF: the captcha image.
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xf9\x04\x01\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
/// The login page: the form, the captcha image and the field for its answer.
const LOGIN_PAGE: &str = "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<img class=\"captcha\" src=\"captcha.php?r=7\" alt=\"CAPTCHA\">\
<input type=\"text\" name=\"code\" value=\"\">\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>";
/// The site's answer to a login with a wrong or no answer.
const REFUSED: &str = "<html><body><div class=\"error\"><span class=\"reason\">The code you typed is wrong.</span></div></body></html>";

/// The mock site: `dredgrbenchcaptcha`'s pages behind the session `cookie`, the login page with
/// the image, the login taking only the right answer.
fn site_config(cookie: &str) -> Value {
    let mut s = crate::baseline::login_site(cookie, 100);
    s["torrent_bytes"] = json!(arr::GRAB_BYTES);
    let gif: String = GIF.iter().map(|&b| char::from(b)).collect();
    let routes = s["routes"].as_array_mut().expect("routes");
    routes.retain(|r| r["path"] != "login.php" && r["path"] != "takelogin.php");
    routes.extend([
        json!({"method": "GET", "path": "login.php", "body": LOGIN_PAGE}),
        json!({"method": "GET", "path": "captcha.php", "content_type": "image/gif", "body": gif, "body_latin1": true}),
        json!({"method": "POST", "path": "takelogin.php", "body_has": format!("code={ANSWER}"), "login": true, "status": 302, "headers": [["Location", "welcome.php"]]}),
        json!({"method": "POST", "path": "takelogin.php", "body": REFUSED}),
    ]);
    s["record"] = json!(true);
    s
}

fn site_url() -> String {
    format!("http://{}:{}/site/{}/", SITE.1, rig::MOCK_PORT, SITE.0)
}

/// The captcha site's requests since `mark`: method, URI, status and, for a login, whether it
/// carried the answer.
fn site_requests(mark: u64) -> Vec<String> {
    mock_log_since(mark)
        .iter()
        .filter(|e| e["site"] == SITE.0)
        .map(|e| {
            let uri = e["uri"].as_str().unwrap_or("?");
            let body = e["body"].as_str().unwrap_or("");
            let answer = if e["method"] == "POST" { if body.contains(&format!("code={ANSWER}")) { " (the answer)" } else { " (NO answer)" } } else { "" };
            format!("{} {} -> {}{answer}", e["method"].as_str().unwrap_or("?"), uri.rsplit_once(&format!("/site/{}/", SITE.0)).map_or(uri, |(_, p)| p), e["status"])
        })
        .collect()
}

/// A search through Prowlarr's indexer 1: the releases it gave and the site's requests.
fn prowlarr_search(key: &str) -> Value {
    std::thread::sleep(Duration::from_millis(2100));
    let mark = log_mark();
    let r = api(&rig::prowlarr_url(""), key, "GET", "/api/v1/search?query=mock&indexerIds=1&type=search", None);
    let releases = r.json().as_array().map_or(0, Vec::len);
    json!({"status": r.status, "releases": releases, "site": site_requests(mark)})
}

/// Prowlarr's edit form with the captcha: fetched (`checkCaptcha` with the indexer as it stands),
/// the answer typed into the field, the indexer saved (`PUT`, whose test logs in with it).
fn prowlarr_answer(key: &str, item: &mut Value, put: bool) -> Value {
    let base = rig::prowlarr_url("");
    let mark = log_mark();
    let c = api(&base, key, "POST", "/api/v1/indexer/action/checkCaptcha", Some(&item.to_string()));
    let image = c.json()["captchaRequest"]["imageData"].as_str().map(str::to_string);
    let field = item["fields"].as_array_mut().expect("fields").iter_mut().find(|f| f["type"] == "cardigannCaptcha").expect("a cardigannCaptcha field in Prowlarr's schema");
    field["value"] = json!(ANSWER);
    let field_name = field["name"].clone();
    let r = if put { api(&base, key, "PUT", "/api/v1/indexer/1", Some(&item.to_string())) } else { api(&base, key, "POST", "/api/v1/indexer", Some(&item.to_string())) };
    json!({"checkCaptcha": c.status, "image": image.is_some(), "field": field_name, "save": r.status, "saveBody": r.body.chars().take(300).collect::<String>(), "site": site_requests(mark)})
}

/// A table of Prowlarr's database in its backup, every row as an object.
fn backup_rows(backup: &Path, table: &str, scratch: &Path) -> Vec<Value> {
    use dredgr_server::import::zip;
    use dredgr_server::store::rusqlite::{Connection, OpenFlags, types::ValueRef};
    let bytes = std::fs::read(backup).expect("the backup");
    let entries = zip::entries(&bytes).expect("the backup's entries");
    let db = entries.iter().find(|e| e.name == "prowlarr.db").expect("prowlarr.db in the backup");
    std::fs::write(scratch, zip::read(&bytes, db, 1 << 30).expect("prowlarr.db")).expect("write the database");
    let c = Connection::open_with_flags(scratch, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open the database");
    let mut q = c.prepare(&format!("SELECT * FROM {table}")).expect("the table");
    let names: Vec<String> = q.column_names().map(str::to_string).collect();
    let rows = q
        .query_map([], |r| {
            let mut o = serde_json::Map::new();
            for (i, n) in names.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    ValueRef::Blob(b) => json!(format!("<{} bytes>", b.len())),
                };
                o.insert(n.clone(), v);
            }
            Ok(Value::Object(o))
        })
        .expect("rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("row");
    drop(q);
    drop(c);
    let _ = std::fs::remove_file(scratch);
    rows
}

/// The app's turn through dredgr before the user answers: its test of the entry, an RSS sync and
/// an interactive search; what it was told and what it holds against the entry afterwards.
fn before_answer(app: &Arr, entry: u64, findings: &mut Vec<String>) -> Value {
    let label = format!("{} through dredgr before the answer", app.name);
    let mark = log_mark();
    let t = api(&app.url(""), &app.key, "POST", "/api/v3/indexer/testall", None).json();
    let test = t.as_array().and_then(|a| a.iter().find(|x| x["id"] == entry)).cloned().unwrap_or(Value::Null);
    if test["isValid"] != false {
        findings.push(format!("{label}: the entry's test: {test}, due a failure"));
    }
    std::thread::sleep(Duration::from_millis(2100));
    let sync = rss_sync(app);
    let failed_rss = arr::indexer_failures(app);
    std::thread::sleep(Duration::from_millis(2100));
    let (what, query) = if app.name == "sonarr" { ("episodeId", 2) } else { ("movieId", 1) };
    let r = crate::http::request("GET", &app.url(&format!("/api/v3/release?{what}={query}")), &[("X-Api-Key", &app.key)], None, 120).expect("the app's search");
    let found = r.json().as_array().map_or(0, |a| a.iter().filter(|x| x["indexerId"] == entry).count());
    let failures = arr::indexer_failures(app);
    let site = site_requests(mark);
    eprintln!("  {label}: test {}, RSS {} ({:?} reports), search {found} releases; the app holds {failures:?}; the site saw {site:?}", test["isValid"], sync.status, sync.found);
    if found != 0 || sync.found.is_some_and(|n| n > 0) {
        findings.push(format!("{label}: releases through an indexer that cannot log in: RSS {:?}, search {found}", sync.found));
    }
    if failed_rss.is_empty() {
        findings.push(format!("{label}: the RSS sync left no failure on the entry: the app was not told the indexer fails"));
    }
    if site.iter().any(|s| s.starts_with("POST")) {
        findings.push(format!("{label}: dredgr sent a login without the answer: {site:?}"));
    }
    json!({"test": test, "rss": {"status": sync.status, "found": sync.found, "requests": sync.requests}, "failuresAfterRss": failed_rss, "searchFound": found, "failures": failures, "site": site})
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    set_site(SITE.0, site_config(COOKIE));
    let dir = rig::run_dir().join("arrcaptcha");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("run dir");
    let mut findings = Vec::new();
    let mut record = serde_json::Map::new();

    let log: Log = Arc::default();
    Proxy::start("sonarr", 18989, 8989, Arc::clone(&log));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let apps = [crate::arr_bench::start_seeded_with("sonarr", &dir.join("sonarr"), ""), crate::arr_bench::start_seeded_with("radarr", &dir.join("radarr"), "")];
    let folders: Vec<(PathBuf, PathBuf)> = apps.iter().map(|a| (dir.join(format!("{}-blackhole", a.name)), dir.join(format!("{}-nzb", a.name)))).collect();
    for (a, f) in apps.iter().zip(&folders) {
        add_blackhole(a, &f.0);
        std::fs::create_dir_all(&f.1).expect("nzb folder");
    }

    // Prowlarr and the captcha site's indexer, added as a user adds it: the captcha fetched and
    // answered in the add form.
    let prowlarr = arr::start_prowlarr_with(&[], &[("dredgrbenchcaptcha", &site_url())]);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let pk = prowlarr.key.clone();
    let base = rig::prowlarr_url("");
    let schema = api(&base, &pk, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut item = schema.iter().find(|i| i["definitionName"] == "dredgrbenchcaptcha").expect("dredgrbenchcaptcha in Prowlarr's schema").clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(SITE.0);
    set_field(&mut item, "baseUrl", json!(site_url()));
    for (k, v) in crate::baseline::LOGIN_SETTINGS {
        set_field(&mut item, k, json!(v));
    }
    let add = prowlarr_answer(&pk, &mut item, false);
    eprintln!("  Prowlarr's add with the captcha answered: {add}");
    assert_eq!(add["save"], 201, "Prowlarr: adding the captcha site");
    let first = prowlarr_search(&pk);
    eprintln!("  Prowlarr's first search after the add: {first}");
    // When the add left no session, the user answers a new captcha in the edit form and saves.
    let mut edit = Value::Null;
    let mut after_edit = Value::Null;
    if first["releases"] == 0 {
        let mut saved = api(&base, &pk, "GET", "/api/v1/indexer/1", None).json();
        edit = prowlarr_answer(&pk, &mut saved, true);
        eprintln!("  Prowlarr's edit with a new captcha answered: {edit}");
        after_edit = prowlarr_search(&pk);
        eprintln!("  Prowlarr's search after the edit: {after_edit}");
    }
    record.insert("prowlarr".into(), json!({"add": add, "firstSearch": first, "edit": edit, "searchAfterEdit": after_edit}));
    let works = first["releases"] != 0 || after_edit["releases"] != 0;
    if !works {
        findings.push("Prowlarr gets no session for the captcha site: neither the add nor the edit with the answer leaves one, so the apps cannot use it there".into());
        return finish(record, findings, &pk);
    }

    // The two apps, synced and using Prowlarr.
    let app_schema = api(&base, &pk, "GET", "/api/v1/applications/schema", None).json();
    for (a, port) in [(&apps[0], 18989), (&apps[1], 17878)] {
        let implementation = if a.name == "sonarr" { "Sonarr" } else { "Radarr" };
        let mut app = app_schema.as_array().and_then(|s| s.iter().find(|i| i["implementation"] == implementation)).expect("app in Prowlarr's schema").clone();
        app["name"] = json!(implementation);
        app["syncLevel"] = json!("fullSync");
        set_field(&mut app, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut app, "baseUrl", json!(format!("http://127.0.0.1:{port}")));
        set_field(&mut app, "apiKey", json!(a.key));
        let r = api(&base, &pk, "POST", "/api/v1/applications", Some(&app.to_string()));
        assert_eq!(r.status, 201, "Prowlarr: adding {implementation}: {:.300}", r.body);
    }
    let started = Instant::now();
    while apps.iter().any(|a| entries(a).is_empty()) {
        if started.elapsed() > Duration::from_secs(120) {
            findings.push(format!("Prowlarr's sync made no entry in {:?} in 2 min; the site saw {:?}", apps.iter().filter(|a| entries(a).is_empty()).map(|a| a.name).collect::<Vec<_>>(), site_requests(0)));
            return finish(record, findings, &pk);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    recorded::settle(&pk, &log);
    let synced: Vec<Vec<Value>> = apps.iter().map(entries).collect();
    let indexers = [Indexer { id: 1, site: SITE.0.into(), url: site_url(), kind: Kind::Html, newznab: false, via: None, pass: vec![("Cookie", COOKIE)] }];
    let mut through_prowlarr = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        assert_eq!(synced[n].iter().map(indexer_of).collect::<Vec<_>>(), [Some(1)], "{}: one entry, for Prowlarr's indexer 1", a.name);
        through_prowlarr.push(use_app(a, "Prowlarr", &indexers, &synced[n], &folders[n], &mut findings));
    }
    if !findings.is_empty() {
        findings.push("the apps could not use the captcha site through Prowlarr: nothing to carry over".into());
        return finish(record, findings, &pk);
    }

    // Prowlarr's backup: what it holds of the indexer's session and of the answer.
    let backup = prowlarr_backup(&pk, &rig::run_dir().join("arr/prowlarr"));
    let scratch = dir.join("backup.db");
    let status = backup_rows(&backup, "IndexerStatus", &scratch);
    let indexer_row = backup_rows(&backup, "Indexers", &scratch);
    let settings: Value = indexer_row.first().and_then(|r| r["Settings"].as_str()).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
    let cookies_kept = status.iter().any(|r| r["Cookies"].as_str().is_some_and(|c| c.contains(COOKIE.split('=').nth(1).expect("value"))));
    eprintln!("  Prowlarr's backup: IndexerStatus {status:?}; the indexer's extraFieldData {}", settings["extraFieldData"]);
    record.insert("backup".into(), json!({"indexerStatus": status, "extraFieldData": settings["extraFieldData"], "sessionCookieKept": cookies_kept}));
    drop(prowlarr);

    // `dredgr import` and dredgr on Prowlarr's address.
    let config = json!({"listen": format!("127.0.0.1:{}", rig::PROWLARR_PORT), "data_dir": dir.join("dredgr"), "definitions_url": "", "definitions": [rig::root().join("rig/defs")]});
    let config_path = dir.join("dredgr.json");
    std::fs::write(&config_path, config.to_string()).expect("dredgr config");
    let bin = rig::dredgr_bin();
    let out = std::process::Command::new(&bin).arg("import").arg(&backup).arg("--config").arg(&config_path).output().expect("dredgr import");
    let report = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    eprintln!("dredgr import:\n{report}");
    assert!(out.status.success(), "dredgr import failed");
    // Prowlarr keeps the answer its form sent in the indexer's settings (`CAPTCHA`): no setting
    // of the definition, nothing for the user to hear about.
    if report.contains("CAPTCHA") {
        findings.push(format!("the import reports Prowlarr's captcha answer as a setting: {report}"));
    }
    // Its session is taken (D-270), when the backup holds one.
    if cookies_kept && !report.contains(" 1 login session(s)") {
        findings.push(format!("the import did not take the session Prowlarr's backup holds: {report}"));
    }
    record.insert("import".into(), json!(report));
    let mut sut = rig::start_dredgr_at(&bin, &config_path, "arr-captcha-dredgr.log");
    sut.key = pk.clone();
    eprintln!("dredgr {} is up on Prowlarr's address", sut.version);

    // dredgr's first sync: nothing to write.
    let from = log.lock().expect("log").len();
    for a in call(&pk, "GET", "/apps", None).1.as_array().expect("apps") {
        let (status, answer) = call(&pk, "POST", &format!("/apps/{}/sync", a["id"]), None);
        assert_eq!(status, 200, "dredgr's sync of {}: {answer}", a["name"]);
    }
    settle(&pk, &log);
    let sent: Vec<Value> = log.lock().expect("log")[from..].iter().filter(|r| r["method"] != "GET" && r["path"] != "/api/v3/indexer/test").cloned().collect();
    if !sent.is_empty() {
        findings.push(format!("dredgr's first sync wrote to the apps: {sent:?}"));
    }

    // Across the switch: the apps use the site through dredgr on Prowlarr's session, as through
    // Prowlarr, and the site sees no login (no login page, no captcha, no login sent).
    let mut across = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        let mark = log_mark();
        let turn = use_app(a, "dredgr across the switch", &indexers, &entries(a), &folders[n], &mut findings);
        let logins: Vec<String> = site_requests(mark).into_iter().filter(|s| s.contains("login") || s.contains("captcha")).collect();
        if !logins.is_empty() {
            findings.push(format!("{} across the switch: the site saw a login on Prowlarr's session: {logins:?}", a.name));
        }
        let failures = arr::indexer_failures(a);
        if !failures.is_empty() {
            findings.push(format!("{} across the switch: the app holds a failure against the entry: {failures:?}", a.name));
        }
        compare_turns(a.name, &through_prowlarr[n], &turn, &mut findings);
        across.push(turn);
    }
    record.insert("acrossTheSwitch".into(), json!({"sonarr": across[0], "radarr": across[1]}));
    if !findings.is_empty() {
        drop(sut);
        return finish(record, findings, &pk);
    }

    // The site ends the session: from now on only a new login, with a new answer, gets in.
    set_site(SITE.0, site_config(COOKIE_LATER));
    let indexers = [Indexer { id: 1, site: SITE.0.into(), url: site_url(), kind: Kind::Html, newznab: false, via: None, pass: vec![("Cookie", COOKIE_LATER)] }];

    // Until the user answers: the apps' turn, then the captcha dredgr shows.
    let mut before = serde_json::Map::new();
    for (n, a) in apps.iter().enumerate() {
        let entry = synced[n][0]["id"].as_u64().expect("entry id");
        before.insert(a.name.into(), before_answer(a, entry, &mut findings));
    }
    let (status, waiting) = call(&pk, "GET", "/indexers/1/captcha", None);
    let shown = waiting["captcha"].clone();
    let image_ok = shown["contentType"] == "image/gif" && shown["imageData"].as_str() == Some(dredgr_engine::filter::base64_encode(GIF).as_str());
    eprintln!("  dredgr's captcha: {status}, the site's image {image_ok}, id {}", shown["id"]);
    if status != 200 || !image_ok {
        findings.push(format!("dredgr shows no captcha to answer: {status} {waiting}"));
        drop(sut);
        return finish(record, findings, &pk);
    }

    // The user answers it; dredgr logs in with it at once.
    let mark = log_mark();
    let (status, test) = call(&pk, "POST", "/indexers/1/captcha/answer", Some(&json!({"captchaId": shown["id"], "answer": ANSWER})));
    let site = site_requests(mark);
    eprintln!("  the answer: {status} {test}; the site saw {site:?}");
    if status != 200 || test["ok"] != true {
        findings.push(format!("the answer at dredgr: {status} {test}"));
    }
    let failures_left: Vec<Value> = apps.iter().map(|a| json!({"app": a.name, "failures": arr::indexer_failures(a)})).collect();
    record.insert("beforeAnswer".into(), Value::Object(before));
    record.insert("answer".into(), json!({"captcha": {"id": shown["id"], "contentType": shown["contentType"]}, "status": status, "test": test, "site": site, "appsHold": failures_left}));

    // The apps carry on through dredgr as through Prowlarr.
    let mut through_dredgr = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        let mark = log_mark();
        let turn = use_app(a, "dredgr", &indexers, &entries(a), &folders[n], &mut findings);
        let logins: Vec<String> = site_requests(mark).into_iter().filter(|s| s.contains("login")).collect();
        if !logins.is_empty() {
            findings.push(format!("{}: dredgr logged in again after the answer: {logins:?}", a.name));
        }
        compare_turns(a.name, &through_prowlarr[n], &turn, &mut findings);
        through_dredgr.push(turn);
    }
    drop(sut);
    record.insert("throughProwlarr".into(), json!({"sonarr": through_prowlarr[0], "radarr": through_prowlarr[1]}));
    record.insert("throughDredgr".into(), json!({"sonarr": through_dredgr[0], "radarr": through_dredgr[1]}));
    finish(record, findings, &pk)
}

/// The record written, the findings shown; true when there are none.
fn finish(mut record: serde_json::Map<String, Value>, findings: Vec<String>, key: &str) -> bool {
    record.insert("findings".into(), json!(findings));
    let path = rig::run_dir().join("arr-captcha.json");
    std::fs::write(&path, serde_json::to_string_pretty(&Value::Object(record)).expect("json").replace(key, "{APIKEY}")).expect("write the record");
    for f in &findings {
        eprintln!("DIFFERENT: {f}");
    }
    let ok = findings.is_empty();
    eprintln!(
        "\n{}; the run's record: {}",
        if ok { "the captcha site crosses the switch on Prowlarr's session; once the site ends it, the apps are told it fails until the user answers dredgr's captcha, then use it as through Prowlarr" } else { "the captcha switch FAILED (see above)" },
        path.display()
    );
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The site's routes: the login page shows the image, the image is the GIF's bytes, the
    /// login with the answer comes before the refusal.
    #[test]
    fn the_site_takes_only_the_answer() {
        let s = site_config(COOKIE);
        let routes = s["routes"].as_array().expect("routes");
        let paths: Vec<(&str, Option<&str>)> = routes.iter().map(|r| (r["path"].as_str().unwrap_or(""), r["body_has"].as_str())).collect();
        let login = paths.iter().position(|p| *p == ("takelogin.php", Some("code=ACC7Q"))).expect("the login with the answer");
        let refused = paths.iter().position(|p| *p == ("takelogin.php", None)).expect("the refusal");
        assert!(login < refused, "{paths:?}");
        assert_eq!(paths.iter().filter(|p| p.0 == "login.php").count(), 1);
        let img = routes.iter().find(|r| r["path"] == "captcha.php").expect("image");
        let bytes: Vec<u8> = img["body"].as_str().expect("body").chars().map(|c| c as u8).collect();
        assert_eq!(bytes, GIF);
        assert!(LOGIN_PAGE.contains("class=\"captcha\"") && LOGIN_PAGE.contains("name=\"code\""));
    }
}
