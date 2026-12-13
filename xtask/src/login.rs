//! `cargo xtask login`: how Prowlarr logs in, observed on the rig's login probe definitions
//! (`rig/defs/dredgrlogin*.yml`) against mock sites that require a session.
//!
//! Each scenario is a definition, a mock site (its login pages, its session and its logged-out
//! answer) and a list of steps: add the indexer, search, test it, change the site. For every step
//! the mock records what Prowlarr sent upstream; Prowlarr's answer and those requests are written
//! to `verify/golden/prowlarr-<version>/login/`, one file per scenario, with the scenario
//! itself, which [`scenarios`] reads back for the next recording. Nothing leaves loopback; the
//! run happens inside the rig namespace. Each scenario's site has its own host (a hash of its
//! name); the definitions' scenarios run side by side (`SERIAL=1` one at a time).

use std::time::Duration;

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::search::{
    CompiledDefinition, Config, Grabbed, Method, Query, Request, Response, SearchError, SearchType, Step as RunStep,
    run_blocking,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, golden_body, golden_body_bytes, logged_body, mock};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// A golden keeps the steps it was recorded from as its `plan` ([`Step::stored`] reads one back).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Step {
    /// Add the indexer through the API; Prowlarr tests it first.
    Add,
    /// A search through the Torznab feed with this keyword (empty: RSS).
    Search(&'static str),
    /// Prowlarr's "Test" button (`POST /api/v1/indexer/test`).
    Test,
    /// Replace the mock site's configuration.
    Site(Value),
    /// What Prowlarr's settings form does for a `cardigannCaptcha` field: `POST
    /// /api/v1/indexer/action/checkCaptcha` with the indexer as it stands (the image comes back).
    Captcha,
    /// Type this into the `cardigannCaptcha` field, as a user who read the image would.
    Answer(&'static str),
    /// A grab, as an app sends it: the first download link of the last search's feed.
    Grab,
}

pub(crate) struct Scenario {
    pub name: &'static str,
    pub def: &'static str,
    pub settings: Vec<(&'static str, &'static str)>,
    pub site: Value,
    pub steps: Vec<Step>,
}

impl Step {
    /// A step of a golden's `plan`, as [`Step`] serializes ([`leaked`]).
    ///
    /// # Panics
    /// When `v` is not a step.
    fn stored(v: &Value) -> Step {
        match v.as_str() {
            Some("add") => Step::Add,
            Some("test") => Step::Test,
            Some("captcha") => Step::Captcha,
            Some("grab") => Step::Grab,
            _ if v.get("search").is_some() => Step::Search(leaked(&v["search"])),
            _ if v.get("answer").is_some() => Step::Answer(leaked(&v["answer"])),
            _ if v.get("site").is_some() => Step::Site(v["site"].clone()),
            _ => panic!("not a step: {v}"),
        }
    }
}

/// A golden's text, leaked: a process reads the goldens a few times at most.
fn leaked(v: &Value) -> &'static str {
    Box::leak(v.as_str().unwrap_or_else(|| panic!("not a text: {v}")).into())
}

/// `verify/golden/prowlarr-<pinned version>/login`.
pub(crate) fn golden_dir() -> std::path::PathBuf {
    rig::root().join(format!("verify/golden/prowlarr-{}/login", rig::pin("PROWLARR_VERSION")))
}

/// The scenarios the newest login goldens keep ([`record`] writes each one's definition,
/// settings, site and plan; [`leaked`]): the pinned version's, or the ones a new pin's recording
/// starts from. A new scenario is appended here until its recording stores it.
///
/// # Panics
/// When there are no login goldens, or one cannot be read as a scenario.
pub(crate) fn scenarios() -> Vec<Scenario> {
    let dir = crate::compare_native::newest_golden("prowlarr", "login").expect("a login golden folder");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("entry").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let g: Value = serde_json::from_str(
                &std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
            )
            .expect("golden JSON");
            let list =
                |v: &Value| v.as_array().cloned().unwrap_or_else(|| panic!("{}: not a list: {v}", path.display()));
            Scenario {
                name: leaked(&g["scenario"]),
                def: leaked(&g["definition"]),
                settings: list(&g["settings"]).iter().map(|kv| (leaked(&kv[0]), leaked(&kv[1]))).collect(),
                site: g["site"].clone(),
                steps: list(&g["plan"]).iter().map(Step::stored).collect(),
            }
        })
        .collect()
}

const LOGOUT_LINK: &str = "<html><head><title>Index</title></head><body><a href=\"index.php\">Home</a> <a href=\"logout.php\">Logout</a></body></html>";
const LOGIN_FORM: &str = "<html><body><div id=\"news\">Welcome</div>\
<form id=\"searchform\" action=\"browse.php\" method=\"get\"><input name=\"search\" value=\"\"></form>\
<form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"hidden\" name=\"csrf\" value=\"tok123\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<input type=\"checkbox\" name=\"keeplogged\" value=\"1\">\
<input type=\"checkbox\" name=\"remember\" value=\"yes\" checked>\
<select name=\"lang\"><option value=\"en\">English</option><option value=\"de\" selected>Deutsch</option></select>\
<textarea name=\"note\">hi</textarea>\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>";

/// A site that logs in with a cookie, in the shape of the classic tracker family: the login
/// answers with a redirect to `welcome.php`, the login test page is `index.php`, and pages need
/// the session cookie, without which they redirect to the login page.
pub(crate) fn cookie_site(cookie: &str, takelogin: Value) -> Value {
    json!({
        "kind": "json",
        "total": 5,
        "session": {
            "cookie": cookie,
            "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Findex.php"]]},
        },
        "routes": [
            {"method": "GET", "path": "index.php", "needs_session": true, "body": LOGOUT_LINK},
            {"method": "GET", "path": "welcome.php", "needs_session": true, "body": LOGOUT_LINK},
            {"method": "GET", "path": "login.php", "body": LOGIN_FORM, "headers": [["Set-Cookie", "pre=1; path=/"]]},
            takelogin,
        ],
    })
}

pub(crate) fn takelogin_ok() -> Value {
    json!({"method": "POST", "path": "takelogin.php", "login": true, "status": 302, "headers": [["Location", "welcome.php"]]})
}

fn site_name(s: &Scenario) -> String {
    s.name.replace('-', "")
}

/// Every scenario's site address: a hash of its name in `127.5.0.0/16` (`corpus::hosts_in`), the
/// same whichever scenarios run.
fn site_urls() -> std::collections::BTreeMap<String, String> {
    let all = scenarios();
    crate::corpus::hosts_in("127.5", all.iter().map(|s| s.name))
        .into_iter()
        .map(|(name, host)| {
            let url = format!("http://{host}:{}/site/{}/", rig::MOCK_PORT, name.replace('-', ""));
            (name, url)
        })
        .collect()
}

/// The name of the scenario's own copy of its definition in Prowlarr. Every scenario gets one:
/// Prowlarr keeps some of a Cardigann indexer's state with the definition, not the indexer (a
/// captcha's login page; scenarios of one definition run at once sent each other's
/// cookies).
fn installed_name(s: &Scenario) -> String {
    format!("{}{}", s.def, site_name(s))
}

fn install_copy(data: &std::path::Path, s: &Scenario, url: &str) {
    let name = installed_name(s);
    let text = crate::compare::definition_text(s.def);
    let mut out = String::new();
    let (mut id, mut link) = (false, false);
    for line in text.lines() {
        if line == format!("id: {}", s.def) {
            out.push_str(&format!("id: {name}"));
            id = true;
        } else if line.starts_with("name: ") {
            out.push_str(&format!("name: {name}"));
        } else if line.starts_with("  - http://127.0.0.1:") {
            out.push_str(&format!("  - {url}"));
            link = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    assert!(id && link, "{}: no id or link line", s.def);
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    std::fs::write(dir.join(format!("{name}.yml")), out).expect("write definition");
}

fn item_fields_of(schema: &[Value], def: &str) -> Vec<Value> {
    schema.iter().find(|x| x["definitionName"] == def).and_then(|x| x["fields"].as_array().cloned()).unwrap_or_default()
}

/// The indexer resource Prowlarr's API takes, from its schema.
fn resource(schema: &[Value], s: &Scenario, url: &str) -> Value {
    let def = installed_name(s);
    let mut item = schema
        .iter()
        .find(|x| x["definitionName"] == def)
        .unwrap_or_else(|| {
            panic!("{def} is not in Prowlarr's schema: Prowlarr did not load it (see .rig/run/prowlarr.log)")
        })
        .clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(s.name);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(url);
        }
        for (name, value) in &s.settings {
            if field["name"] == *name {
                field["value"] = if field["type"] == "checkbox" { json!(*value == "true") } else { json!(value) };
            }
        }
    }
    item
}

/// The mock's log for one site from sequence number `since` on, reduced to what a comparison
/// needs.
fn upstream(site: &str, since: u64) -> Vec<Value> {
    crate::compare::mock_log(site, since)
        .into_iter()
        .map(|e| {
            let headers: Vec<Value> = e["headers"]
                .as_array()
                .map(|h| {
                    h.iter()
                        .filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host")))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            json!({"method": e["method"], "uri": e["uri"], "headers": headers, "body": logged_body(&e, "body"),
                "status": e["status"], "resp_headers": e["resp_headers"], "resp_body": logged_body(&e, "resp_body")})
        })
        .collect()
}

/// A site configuration with answer recording on.
fn recorded(site: &Value) -> Value {
    let mut site = site.clone();
    site["record"] = json!(true);
    site
}

/// Prowlarr's answers as kept: long enough for a login's error message with non-ASCII text, which
/// its API writes as `\uXXXX` escapes.
fn short(s: &str) -> String {
    s.chars().take(1000).collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let only: Vec<String> = std::env::args().skip(2).collect();
    let scenarios: Vec<Scenario> = scenarios()
        .into_iter()
        .filter(|s| only.is_empty() || only.iter().any(|o| s.name.starts_with(o.as_str())))
        .collect();
    let all_urls = site_urls();
    let urls: Vec<String> = scenarios.iter().map(|s| all_urls[s.name].clone()).collect();
    for s in &scenarios {
        let r = mock("PUT", &format!("/__mock/sites/{}", site_name(s)), Some(&recorded(&s.site).to_string()));
        assert_eq!(r.status, 200, "mock rejected site {}: {}", s.name, r.body);
    }
    let data = rig::run_dir().join("prowlarr-login");
    let _ = std::fs::remove_dir_all(&data);
    for (s, url) in scenarios.iter().zip(&urls) {
        install_copy(&data, s, url);
    }
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let schema =
        api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");

    let golden_dir = golden_dir();
    if only.is_empty() {
        let _ = std::fs::remove_dir_all(&golden_dir);
    }
    std::fs::create_dir_all(&golden_dir).expect("golden dir");

    let started = std::time::Instant::now();
    let pairs: Vec<(&Scenario, &String)> = scenarios.iter().zip(&urls).collect();
    let threads = rig::record_threads(pairs.len());
    let out = std::io::stdout();
    crate::corpus_search::par_map(&pairs, threads, |&(s, url)| {
        let (golden, text) = record(s, url, &schema, &prowlarr.key, &version);
        std::fs::write(
            golden_dir.join(format!("{}.json", s.name)),
            serde_json::to_string_pretty(&golden).expect("json") + "\n",
        )
        .expect("write golden");
        use std::io::Write;
        let _ = out.lock().write_all(text.as_bytes());
    });
    println!(
        "\n{} scenarios in {:.0} s ({threads} at once); Prowlarr's answers are in {}",
        scenarios.len(),
        started.elapsed().as_secs_f64(),
        golden_dir.display()
    );

    let mut differences = 0;
    for s in &scenarios {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(golden_dir.join(format!("{}.json", s.name))).expect("golden"),
        )
        .expect("json");
        let diffs = replay(&g);
        println!(
            "dredgr on {}: {}",
            s.name,
            if diffs.is_empty() { "same".to_string() } else { format!("{} difference(s)", diffs.len()) }
        );
        for d in &diffs {
            println!("    {d}");
        }
        differences += diffs.len();
    }
    differences == 0
}

/// One scenario's steps through Prowlarr: its golden document, and what it printed.
fn record(s: &Scenario, url: &str, schema: &[Value], key: &str, version: &str) -> (Value, String) {
    use std::fmt::Write;
    let site = site_name(s);
    let mut item = resource(schema, s, url);
    let def_installed = installed_name(s);
    let mut id: Option<u64> = None;
    let mut links: Vec<String> = Vec::new();
    let mut steps_out = Vec::new();
    let mut text = String::new();
    let _ = writeln!(text, "\n=== {} ({})", s.name, s.def);
    if std::env::var_os("LOGIN_DEBUG").is_some() {
        for e in upstream(&site, 0) {
            let _ = writeln!(text, "    (before the first step) {} {} {}", e["method"], e["uri"], e["headers"]);
        }
    }
    for step in &s.steps {
        let since = crate::compare::mock_seq();
        let (label, answer) = match step {
            Step::Add => {
                let r = api(key, "POST", "/api/v1/indexer", Some(&item.to_string()));
                if r.status == 201 {
                    let v = r.json();
                    id = v["id"].as_u64();
                    item = v;
                }
                (
                    "add".to_string(),
                    json!({"status": r.status, "body": if r.status == 201 { json!("") } else { json!(short(&r.body)) }}),
                )
            }
            Step::Search(q) => {
                let Some(id) = id else { continue };
                let mut params = vec![("t", "search")];
                if !q.is_empty() {
                    params.push(("q", q));
                }
                let feed = rig::prowlarr_url(&format!("/{id}/api?{}&apikey={key}", encode(&params)));
                let r = http::get(&feed, 120).expect("feed");
                let items = if r.status == 200 { feed_items(&r.body).len() } else { 0 };
                let error = if r.status != 200 || r.body.contains("<error") { short(&r.body) } else { String::new() };
                links = enclosures(&r.body);
                (format!("search {q:?}"), json!({"status": r.status, "items": items, "error": error}))
            }
            Step::Grab => {
                let Some(link) = links.first() else { continue };
                let (r, body) = http::request_bytes("GET", link, &[], None, 120).expect("grab");
                ("grab".to_string(), grab_answer(&r, &body))
            }
            Step::Test => {
                if id.is_none() {
                    continue;
                }
                let r = api(key, "POST", "/api/v1/indexer/test", Some(&item.to_string()));
                ("test".to_string(), json!({"status": r.status, "body": short(&r.body)}))
            }
            Step::Site(cfg) => {
                let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&recorded(cfg).to_string()));
                assert_eq!(r.status, 200, "mock rejected site change: {}", r.body);
                ("site change".to_string(), json!({}))
            }
            Step::Captcha => {
                let r = api(key, "POST", "/api/v1/indexer/action/checkCaptcha", Some(&item.to_string()));
                let body = serde_json::from_str::<Value>(&r.body).unwrap_or_else(|_| json!(short(&r.body)));
                ("captcha".to_string(), json!({"status": r.status, "body": body}))
            }
            Step::Answer(answer) => {
                let field =
                    item["fields"].as_array_mut().expect("fields").iter_mut().find(|f| f["type"] == "cardigannCaptcha");
                let field =
                    field.unwrap_or_else(|| panic!("{}: no cardigannCaptcha field in Prowlarr's schema", s.def));
                field["value"] = json!(answer);
                (format!("answer {answer:?}"), json!({"field": field["name"]}))
            }
        };
        std::thread::sleep(SETTLE);
        let up = upstream(&site, since);
        let _ = writeln!(text, "--- {label}: {answer}");
        for e in &up {
            let hs: Vec<String> = e["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|kv| format!("{}: {}", kv[0].as_str().unwrap(), kv[1].as_str().unwrap()))
                .collect();
            let _ = writeln!(
                text,
                "    {} {} -> {}  body={}\n      {}",
                e["method"].as_str().unwrap(),
                e["uri"].as_str().unwrap(),
                e["status"],
                e["body"],
                hs.join(" | ")
            );
        }
        steps_out.push(json!({"step": label, "answer": answer, "upstream": up}));
    }
    let mut golden = json!({
        "prowlarr": version,
        "scenario": s.name,
        "definition": s.def,
        "url": url,
        "settings": s.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "site": s.site,
        "plan": s.steps,
        "steps": steps_out,
    });
    // The settings form Prowlarr offers for a captcha definition, as its schema has it.
    let captcha_fields: Vec<Value> =
        item_fields_of(schema, &def_installed).into_iter().filter(|f| f["type"] == "cardigannCaptcha").collect();
    if !captcha_fields.is_empty() {
        golden["captcha_fields"] = json!(captcha_fields);
    }
    (golden, text)
}

/// The download links of a feed (`<enclosure url="...">`), unescaped.
pub(crate) fn enclosures(body: &str) -> Vec<String> {
    body.split("<enclosure url=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .map(|l| l.replace("&amp;", "&"))
        .collect()
}

/// What a grab answered, as kept in a golden: whether it is the torrent file (the mock's start
/// with `d8:announce`), else its start.
pub(crate) fn grab_answer(r: &http::Reply, body: &[u8]) -> Value {
    let torrent = body.starts_with(b"d8:announce") && body.ends_with(b"e");
    json!({
        "status": r.status,
        "content_type": r.header("content-type").unwrap_or(""),
        "location": r.header("location").unwrap_or(""),
        "bytes": body.len(),
        "torrent": torrent,
        "body": if torrent { String::new() } else { short(&String::from_utf8_lossy(body)) },
    })
}

/// Headers the transport sets (or the mock's client adds); not compared.
const TRANSPORT_HEADERS: &[&str] =
    &["connection", "accept-encoding", "content-type", "content-length", "host", "user-agent", "traceparent"];

/// Run a recorded scenario through dredgr's engine, answering each request with the answer the
/// mock gave Prowlarr's request at the same position, and list the differences: requests
/// (method, URI, body, cookies, referer, definition headers) and outcomes. Prowlarr's way with
/// sessions is reproduced: the add-time test runs on a session of its own, which is then dropped
/// (observed: the first search after adding logs in again), and searches Prowlarr answered from
/// its back-off without asking the site are skipped (back-off belongs to the server).
pub(crate) fn replay(g: &Value) -> Vec<String> {
    let name = g["scenario"].as_str().expect("scenario");
    let def_name = g["definition"].as_str().expect("definition");
    let text = std::fs::read_to_string(rig::root().join(format!("rig/defs/{def_name}.yml"))).expect("definition");
    let compiled = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{def_name} does not load: {d:#?}"));
    let mut config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
    for kv in g["settings"].as_array().expect("settings") {
        config.set(kv[0].as_str().unwrap(), kv[1].as_str().unwrap());
    }
    let clock = Clock { now: Timestamp(1_800_000_000), zone: &UTC };
    let mut indexer_session = Session::new();
    // The login page Prowlarr keeps for the next login, whichever session runs it: it
    // keeps it with the definition, not with the indexer's session.
    let mut kept = Session::new();
    let mut diffs = Vec::new();
    let mut link: Option<String> = None;
    for (n, step) in g["steps"].as_array().expect("steps").iter().enumerate() {
        let label = format!("{name} step {n} ({})", step["step"].as_str().unwrap_or("?"));
        let what = step["step"].as_str().unwrap_or("");
        let upstream = step["upstream"].as_array().cloned().unwrap_or_default();
        let answer = &step["answer"];
        let status = answer["status"].as_u64().unwrap_or(0);
        if let Some(text) = what.strip_prefix("answer ") {
            let text: String = serde_json::from_str(text).expect("answer text");
            kept.answer_captcha(&text);
            continue;
        }
        if what == "grab" {
            replay_grab(
                &label,
                &compiled,
                &config,
                clock,
                &mut indexer_session,
                link.as_deref(),
                &upstream,
                answer,
                &mut diffs,
            );
            continue;
        }
        let q = match what {
            "add" | "test" | "captcha" => String::new(),
            w if w.starts_with("search ") => serde_json::from_str::<String>(&w["search ".len()..]).unwrap_or_default(),
            _ => continue,
        };
        if status == 429 && upstream.is_empty() {
            continue;
        }
        let mut throwaway = Session::new();
        let session = if matches!(what, "add" | "captcha") { &mut throwaway } else { &mut indexer_session };
        if let Some(p) = kept.take_pending() {
            session.keep_pending(p);
        }
        let query = Query { kind: SearchType::Search, q: (!q.is_empty()).then_some(q), ..Query::default() };
        let mut sent = 0usize;
        let run = if what == "captcha" {
            compiled.captcha(&config, session, clock)
        } else {
            compiled.search(&config, session, &query, clock)
        };
        let outcome = run_blocking(run, |req| send_as_recorded(&label, &upstream, &mut sent, &mut diffs, req));
        if what == "captcha" {
            // Prowlarr's answer: the image as base64 with its type, or `{}` for a page without one.
            let theirs = &answer["body"]["captchaRequest"];
            let ours = session
                .captcha()
                .map(|c| json!({"type": "image", "contentType": c.content_type, "imageData": base64(&c.data)}));
            if outcome.is_err() || ours.as_ref().unwrap_or(&Value::Null) != theirs {
                diffs.push(format!(
                    "{label}: captcha: prowlarr {theirs} | dredgr {ours:?} ({:?})",
                    outcome.as_ref().err()
                ));
            }
        }
        if let Some(p) = session.take_pending() {
            kept.keep_pending(p);
        }
        // A login the site answered with an error status ends dredgr's search there; Prowlarr
        // asks the page again and fails then (`post-500`; EXPLAINED `login-error-status`).
        let stopped_at_login =
            matches!(&outcome, Err(SearchError::Login(LoginError::Status(_)))) && status != 200 && status != 201;
        // A 429 to a search request that went with a session ends dredgr's search there, failed;
        // Prowlarr logs in and asks again (EXPLAINED `no-login-on-429`).
        let stopped_at_429 =
            matches!(&outcome, Err(SearchError::Status(429))) && sent > 0 && is_429_with_session(&upstream[sent - 1]);
        if sent < upstream.len() && !stopped_at_login && !stopped_at_429 {
            diffs.push(format!("{label}: Prowlarr sent {} request(s), dredgr {sent}", upstream.len()));
        }
        if what == "captcha" {
            continue;
        }
        // Prowlarr's add-time test also fails a search with no results; that rule is
        // the server's, so it is checked here, not in the engine.
        let prowlarr_ok = match what {
            "add" => status == 201,
            _ => status == 200,
        };
        // A login that met a captcha: Prowlarr's "Found captcha during automatic login" (only add
        // and test answers carry the reason; a failed search answers with the back-off).
        let their_captcha = answer["body"].as_str().is_some_and(|b| b.contains("Found captcha during automatic login"));
        let our_captcha = matches!(&outcome, Err(SearchError::Login(LoginError::Captcha)));
        if matches!(what, "add" | "test") && their_captcha != our_captcha {
            diffs.push(format!(
                "{label}: stopped at a captcha: prowlarr {their_captcha}, dredgr {our_captcha} ({:?})",
                outcome.as_ref().err()
            ));
        }
        let no_results_rule = matches!(what, "add" | "test")
            && answer["body"].as_str().is_some_and(|b| b.contains("no results were returned"));
        if what.starts_with("search ")
            && let Ok(o) = &outcome
        {
            link = o.releases.first().and_then(|r| r.download()).map(str::to_string);
        }
        match (&outcome, prowlarr_ok) {
            (Ok(o), true) => {
                let items = answer["items"].as_u64();
                if let Some(items) = items
                    && items as usize != o.releases.len()
                {
                    diffs.push(format!("{label}: Prowlarr {items} items, dredgr {}", o.releases.len()));
                }
            }
            (Ok(o), false) if no_results_rule && o.releases.is_empty() => {}
            (Ok(o), false) => diffs.push(format!(
                "{label}: Prowlarr failed ({status} {}), dredgr found {} releases",
                short(&answer.to_string()),
                o.releases.len()
            )),
            (Err(_), true) if stopped_at_429 => {}
            (Err(e), true) => diffs.push(format!("{label}: Prowlarr succeeded, dredgr failed: {e}")),
            (Err(_), false) => {}
        }
        // A login turned away by an `error` check: Prowlarr's add answer ends in the same message
        // (read from a page in the definition's encoding).
        if what == "add"
            && let Err(SearchError::Login(LoginError::Rejected(ours))) = &outcome
            && let Some(theirs) = prowlarr_login_message(answer)
            && theirs != *ours
        {
            diffs.push(format!("{label}: login message: prowlarr {theirs:?} | dredgr {ours:?}"));
        }
    }
    diffs
}

/// Whether a recorded upstream request carried a `Cookie` and was answered 429.
fn is_429_with_session(req: &Value) -> bool {
    req["status"].as_u64() == Some(429)
        && req["headers"]
            .as_array()
            .is_some_and(|h| h.iter().any(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("cookie"))))
}

/// A grab step: dredgr's engine fetches `link` with the indexer's session, answered as Prowlarr
/// was answered. Where Prowlarr gave up and dredgr logs in instead (`verify/EXPLAINED.toml`)
/// the replay stops at that login: the requests up to it and the decision are compared, the rest
/// has no recording. A grab Prowlarr answered from its back-off, unasked, is skipped.
#[allow(clippy::too_many_arguments, reason = "one recorded step's parts, as each replay holds them apart")]
pub(crate) fn replay_grab(
    label: &str,
    compiled: &CompiledDefinition,
    config: &Config,
    clock: Clock<'_>,
    session: &mut Session,
    link: Option<&str>,
    upstream: &[Value],
    answer: &Value,
    diffs: &mut Vec<String>,
) {
    if upstream.is_empty() && answer["status"] == 429 {
        return;
    }
    let Some(link) = link else {
        diffs.push(format!("{label}: no download link from dredgr's last search"));
        return;
    };
    let theirs = answer["torrent"] == true;
    // A download block (`verify/EXPLAINED.toml` `download-block-requests`): dredgr asks
    // for the link's page once and keeps a checked link's answer as the file, where Prowlarr asks
    // again; its requests must be Prowlarr's, in Prowlarr's order, with some left out.
    let subsequence = compiled.definition.download.is_some();
    let mut sent = 0usize;
    // Where dredgr logs in and Prowlarr gave up, the later steps go on from the session as
    // Prowlarr kept it (the login dredgr started cleared it).
    let as_before = session.clone();
    let mut run = compiled.grab(config, session, link, clock);
    let outcome = loop {
        if run.login_due() && !theirs {
            break None;
        }
        match run.step() {
            RunStep::Request(req) => {
                if subsequence {
                    let uri = req.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                    // Prowlarr appends `before`'s query to a path holding a `?` with no `&`
                    // (`dl-beforeget-abs`; EXPLAINED `download-before-query`).
                    let theirs_uri = uri.replacen("/thanks&", "/thanks", 1);
                    let method = if req.method == Method::Post { "POST" } else { "GET" };
                    if let Some(j) = upstream[sent.min(upstream.len())..].iter().position(|p| {
                        (p["uri"] == uri.as_str() || p["uri"] == theirs_uri.as_str()) && p["method"] == method
                    }) {
                        sent += j;
                    }
                    let mut req = req;
                    if theirs_uri != uri && upstream.get(sent).is_some_and(|p| p["uri"] == theirs_uri.as_str()) {
                        req.url = req.url.replacen("/thanks&", "/thanks", 1);
                    }
                    let resp = send_as_recorded(label, upstream, &mut sent, diffs, &req);
                    run.feed(resp);
                    continue;
                }
                let resp = send_as_recorded(label, upstream, &mut sent, diffs, &req);
                run.feed(resp);
            }
            RunStep::Done(o) => break Some(o),
        }
    };
    if sent < upstream.len() && !subsequence {
        diffs.push(format!("{label}: Prowlarr sent {} request(s), dredgr {sent}", upstream.len()));
    }
    drop(run);
    let Some(outcome) = outcome else {
        *session = as_before;
        return;
    };
    // A magnet link: Prowlarr redirects the app to it (a download block's selector or
    // infohash).
    let their_magnet = answer["location"].as_str().filter(|l| l.starts_with("magnet:"));
    let our_magnet = match &outcome {
        Ok(o) => match &o.grabbed {
            Some(Grabbed::Magnet(m)) => Some(m.as_str()),
            _ => None,
        },
        Err(_) => None,
    };
    if their_magnet != our_magnet {
        diffs.push(format!("{label}: magnet: prowlarr {their_magnet:?} | dredgr {our_magnet:?}"));
    }
    let ours =
        matches!(&outcome, Ok(o) if matches!(&o.grabbed, Some(Grabbed::File(r)) if r.body.starts_with(b"d8:announce")));
    if ours != theirs {
        diffs.push(format!(
            "{label}: Prowlarr {} the file, dredgr {}",
            if theirs { "got" } else { "did not get" },
            if ours { "did".to_string() } else { format!("did not ({outcome:?})") }
        ));
    }
}

/// Answer one of dredgr's requests with the answer the mock gave Prowlarr's request at the same
/// position, noting where the two requests differ (method, URI, body, cookies, referer,
/// definition headers).
fn send_as_recorded(
    label: &str,
    upstream: &[Value],
    sent: &mut usize,
    diffs: &mut Vec<String>,
    req: &Request,
) -> Response {
    let k = *sent;
    *sent += 1;
    let Some(p) = upstream.get(k) else {
        diffs.push(format!(
            "{label}: dredgr sent request {} that Prowlarr did not: {:?} {}",
            k + 1,
            req.method,
            req.url
        ));
        return Response { status: 599, headers: Vec::new(), body: Vec::new() };
    };
    let d_uri = req.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
    let d_method = if req.method == Method::Post { "POST" } else { "GET" };
    if p["uri"].as_str() != Some(d_uri.as_str()) || p["method"].as_str() != Some(d_method) {
        diffs.push(format!(
            "{label}: request {}: prowlarr {} {} | dredgr {d_method} {d_uri}",
            k + 1,
            p["method"],
            p["uri"]
        ));
    }
    if p["body"] != golden_body(&names_unescaped(req.body.as_deref().unwrap_or(""))) {
        diffs.push(format!("{label}: request {} body: prowlarr {:?} | dredgr {:?}", k + 1, p["body"], req.body));
    }
    let p_headers: Vec<(String, String)> = p["headers"]
        .as_array()
        .map(|h| {
            h.iter()
                .filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let d_headers: Vec<(String, String)> =
        req.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    let mut names: Vec<&str> = p_headers
        .iter()
        .chain(&d_headers)
        .map(|(k, _)| k.as_str())
        .filter(|k| !TRANSPORT_HEADERS.contains(k))
        .collect();
    names.sort_unstable();
    names.dedup();
    for h in names {
        let pv: Vec<&str> = p_headers.iter().filter(|(k, _)| k == h).map(|(_, v)| v.as_str()).collect();
        let dv: Vec<&str> = d_headers.iter().filter(|(k, _)| k == h).map(|(_, v)| v.as_str()).collect();
        if pv != dv {
            diffs.push(format!("{label}: request {} header {h}: prowlarr {pv:?} | dredgr {dv:?}", k + 1));
        }
    }
    // The transport's part: a 5xx answer is retried, up to 3 attempts, before the
    // engine sees it. Prowlarr's recorded retries are consumed here.
    let mut p = p;
    let mut attempts = 1;
    while (500..600).contains(&p["status"].as_u64().unwrap_or(0))
        && attempts < 3
        && let Some(next) = upstream.get(*sent)
        && next["uri"] == p["uri"]
        && next["method"] == p["method"]
        && next["body"] == p["body"]
    {
        p = next;
        *sent += 1;
        attempts += 1;
    }
    let headers: Vec<(String, String)> = p["resp_headers"]
        .as_array()
        .map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    Response { status: p["status"].as_u64().unwrap_or(0) as u16, headers, body: golden_body_bytes(&p["resp_body"]) }
}

/// Standard base64 with padding, as Prowlarr writes a captcha image.
pub(crate) fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() { char::from(A[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' });
        }
    }
    out
}

/// A login body of dredgr's as Prowlarr writes it, to compare the two: field names unescaped.
/// That is the one deliberate difference in login bodies (`verify/EXPLAINED.toml`), so
/// only the escapes it makes are undone: `%25`, `%26`, `%2B`, `%3D` and bytes from `%80` up, in
/// names; values stay as they are.
fn names_unescaped(body: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    for (n, pair) in body.split('&').enumerate() {
        if n > 0 {
            out.push(b'&');
        }
        let (name, value) = match pair.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (pair, None),
        };
        let bytes = name.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let byte = (bytes[i] == b'%')
                .then(|| name.get(i + 1..i + 3))
                .flatten()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            match byte {
                Some(b) if matches!(b, b'%' | b'&' | b'+' | b'=') || b >= 0x80 => {
                    out.push(b);
                    i += 3;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
        }
        if let Some(v) = value {
            out.push(b'=');
            out.extend_from_slice(v.as_bytes());
        }
    }
    out
}

/// The message at the end of Prowlarr's answer to adding an indexer whose login failed
/// (`... for more details. Error: Wrong password`).
pub(crate) fn prowlarr_login_message(answer: &Value) -> Option<String> {
    let body: Value = serde_json::from_str(answer["body"].as_str()?).ok()?;
    let message = body[0]["errorMessage"].as_str()?;
    message.split_once(". Error: ").map(|(_, m)| m.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP_GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xf9\x04\x01\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";

    #[test]
    fn base64_as_prowlarr_writes_the_captcha() {
        assert_eq!(base64(CAP_GIF), "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==");
        assert_eq!([base64(b""), base64(b"f"), base64(b"fo"), base64(b"foo")], ["", "Zg==", "Zm8=", "Zm9v"]);
    }

    #[test]
    fn names_unescaped_undoes_only_the_declared_escapes() {
        assert_eq!(
            names_unescaped("a b%26c%2Bd%3De%2541=1%26&%EF%EE=%41&x%41=1&solo"),
            b"a b&c+d=e%41=1%26&\xEF\xEE=%41&x%41=1&solo"
        );
    }

    /// Every scenario has a host of its own in `127.5.0.0/16`, recorded in its golden:
    /// scenarios run at once must not share Prowlarr's per-host spacing, and a scenario keeps its
    /// address whichever others run.
    #[test]
    fn every_scenario_has_its_own_host() {
        let urls = site_urls();
        assert_eq!(urls.len(), scenarios().len(), "two scenarios share a name");
        let hosts: std::collections::HashSet<&str> =
            urls.values().map(|u| u.split('/').nth(2).expect("host")).collect();
        assert_eq!(hosts.len(), urls.len(), "two scenarios share a host");
        assert!(hosts.iter().all(|h| h.starts_with("127.5.")), "{hosts:?}");
        let dir = golden_dir();
        for (name, url) in &urls {
            let g: Value =
                serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json"))).expect("golden"))
                    .expect("json");
            assert_eq!(
                g["url"].as_str(),
                Some(url.as_str()),
                "{name}: recorded at another address: `cargo xt login {name}`"
            );
        }
    }

    #[test]
    fn recorded_logins_replay_without_differences() {
        let dir = golden_dir();
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|_| panic!("{} is missing: run `cargo xtask login`", dir.display()));
        let mut all = Vec::new();
        let mut n = 0;
        for e in entries {
            let g: Value =
                serde_json::from_str(&std::fs::read_to_string(e.expect("entry").path()).expect("read")).expect("json");
            all.extend(replay(&g));
            n += 1;
        }
        assert!(n > 0);
        assert!(all.is_empty(), "{} difference(s) in {n} scenarios:\n{}", all.len(), all.join("\n"));
    }
}
