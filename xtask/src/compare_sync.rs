//! `cargo xt compare sync`: what the pinned Prowlarr's application sync writes into the pinned
//! Sonarr (v4) and Radarr, recorded as golden data for dredgr's own sync.
//!
//! The mock serves the two Cardigann bench sites of `cargo xt arr` and Generic Torznab and
//! Newznab sites whose caps cover different categories (TV with anime, movies, audio only, all of
//! them, Usenet). Prowlarr gets an indexer for each (seed settings on one, one added disabled);
//! Sonarr already holds two Torznab entries a user made by hand (one at Prowlarr's feed URL, one
//! straight at a site). Then a sequence of steps: the apps added to Prowlarr; indexers renamed,
//! disabled, re-enabled, given a sync profile, new seed settings, deleted; entries edited and
//! deleted in the app followed by a full sync; a full sync with nothing changed; the sync levels
//! "add and remove only" and "disabled"; app tags; narrower sync categories; an app removed.
//!
//! Prowlarr reaches each app through a logging proxy of this task (`Proxy`), so every request it
//! sends an app is recorded with its body. After each step the task waits until Prowlarr has no
//! command running and has sent nothing for `QUIET` (the step's `settled_ms`), then records each
//! app's indexer entries (`GET /api/v3/indexer`), the requests Prowlarr sent the apps, the
//! requests that reached the mock, and Prowlarr's health messages.
//!
//! Written to `verify/golden/<prowlarr>/sync/sync.json`, API keys replaced by `{PROWLARR_KEY}`,
//! `{SONARR_KEY}` and `{RADARR_KEY}`. Nothing leaves loopback; the run happens inside the rig
//! namespace.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::{self, api};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_newznab::{RSS, page};
use crate::http;
use crate::rig::{self, Arr};

/// How long Prowlarr must have sent the apps nothing (and run no command) for a step to count as
/// settled.
const QUIET: Duration = Duration::from_millis(2500);
/// The longest a step may take to settle.
const SETTLE_LIMIT: Duration = Duration::from_secs(120);

/// The key the Newznab site is given: not a secret, the mock checks nothing.
pub(crate) const SITE_KEY: &str = "dredgrfakekey";

pub(crate) const PROWLARR_URL: &str = "http://127.0.0.1:9696";

/// Every request Prowlarr sent the apps, in order.
pub(crate) type Log = Arc<Mutex<Vec<Value>>>;

/// The version a proxy says its app is (its answers' `X-Application-Version`), when set.
pub(crate) type Version = Arc<Mutex<Option<String>>>;

/// How a proxy plays its app (`cargo xt compare appdown`): `UP` forwards; `CLOSED` reads each
/// request, records it (status 0) and closes the connection without an answer; `REFUSED` stops
/// listening (connections are refused; nothing is recorded) and closes kept connections at their
/// next request; `ERROR` answers each request 503, recorded.
pub(crate) type Down = Arc<std::sync::atomic::AtomicU8>;
pub(crate) const UP: u8 = 0;
pub(crate) const CLOSED: u8 = 1;
pub(crate) const REFUSED: u8 = 2;
pub(crate) const ERROR: u8 = 3;

/// A logging HTTP/1.1 proxy in front of one app: each request is forwarded to the app and
/// recorded (method, path, the body as JSON, the answer's status and, for a JSON object, its id).
pub(crate) struct Proxy;

impl Proxy {
    pub(crate) fn start(app: &'static str, listen: u16, upstream: u16, log: Log) {
        Proxy::start_as(app, listen, upstream, log, Version::default());
    }

    /// [`Proxy::start`], the app's answers saying the version `version` holds when it holds one
    /// (`cargo xt compare arrversion`).
    pub(crate) fn start_as(app: &'static str, listen: u16, upstream: u16, log: Log, version: Version) {
        Proxy::start_full(app, listen, upstream, log, version, Down::default());
    }

    /// [`Proxy::start_as`], the app played as `down` says (`UP`, `CLOSED`, `REFUSED`, `ERROR`).
    pub(crate) fn start_full(app: &'static str, listen: u16, upstream: u16, log: Log, version: Version, down: Down) {
        let bind = move || {
            let l =
                TcpListener::bind(("127.0.0.1", listen)).unwrap_or_else(|e| panic!("proxy for {app} on {listen}: {e}"));
            l.set_nonblocking(true).expect("non-blocking listener");
            l
        };
        let mut listener = Some(bind());
        std::thread::spawn(move || {
            loop {
                if down.load(std::sync::atomic::Ordering::SeqCst) == REFUSED {
                    listener = None;
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let l = listener.get_or_insert_with(bind);
                match l.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let (log, version, down) = (Arc::clone(&log), Arc::clone(&version), Arc::clone(&down));
                        std::thread::spawn(move || {
                            let _ = serve(app, stream, upstream, &log, &version, &down);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
    }
}

/// One request as the proxy read it: method, target, headers, body.
type Request = (String, String, Vec<(String, String)>, Vec<u8>);

/// One request read from `reader`; `None` at the end of the connection.
fn read_request(reader: &mut impl BufRead) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if !line.trim().is_empty() {
            break;
        }
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut headers = Vec::new();
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let header = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let mut body = Vec::new();
    if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            line.clear();
            reader.read_line(&mut line)?;
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk)?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    } else if let Some(len) = header("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.resize(len, 0);
        reader.read_exact(&mut body)?;
    }
    Ok(Some((method, target, headers, body)))
}

fn serve(
    app: &'static str,
    stream: TcpStream,
    upstream: u16,
    log: &Log,
    version: &Version,
    down: &Down,
) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    while let Some((method, target, headers, body)) = read_request(&mut reader)? {
        match down.load(std::sync::atomic::Ordering::SeqCst) {
            CLOSED => {
                log.lock().expect("proxy log").push(json!({"app": app, "method": method, "path": target, "request": null, "status": 0, "answer_id": null, "refusal": "down: closed without an answer", "user_agent": null}));
                let _ = out.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
            REFUSED => {
                // A real app that is down holds no connection: the client sees this one closed
                // and its next connection refused.
                let _ = out.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
            ERROR => {
                log.lock().expect("proxy log").push(json!({"app": app, "method": method, "path": target, "request": null, "status": 503, "answer_id": null, "refusal": "down: 503", "user_agent": null}));
                let text = "Service Unavailable";
                write!(
                    out,
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                )?;
                out.flush()?;
                continue;
            }
            _ => {}
        }
        const DROPPED: [&str; 5] = ["host", "connection", "content-length", "transfer-encoding", "accept-encoding"];
        let forwarded: Vec<(&str, &str)> = headers
            .iter()
            .filter(|(k, _)| !DROPPED.iter().any(|d| k.eq_ignore_ascii_case(d)))
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let text = String::from_utf8_lossy(&body).into_owned();
        let url = format!("http://127.0.0.1:{upstream}{target}");
        // The app's answer goes back with its own headers (Prowlarr reads the app's version from
        // one) but those of the framing, which this proxy sets itself.
        let (status, mut answer_headers, answer) = match http::request_bytes(
            &method,
            &url,
            &forwarded,
            (!body.is_empty() || method == "POST" || method == "PUT").then_some(text.as_str()),
            120,
        ) {
            Ok((r, bytes)) => (r.status, r.headers, bytes),
            Err(e) => (502, vec![("Content-Type".to_string(), "text/plain".to_string())], e.into_bytes()),
        };
        let request = (!text.is_empty()).then(|| {
            serde_json::from_str::<Value>(&text)
                .map_or_else(|_| Value::String(text.clone()), |v| if v.get("fields").is_some() { entry(&v) } else { v })
        });
        let parsed = serde_json::from_slice::<Value>(&answer).ok();
        let answer_id = parsed.as_ref().and_then(|v| v.get("id").cloned());
        let refusal = (status >= 400).then(|| match &parsed {
            Some(Value::Array(a)) => Value::Array(a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"], "isWarning": e["isWarning"]})).collect()),
            Some(Value::Object(o)) => json!({"message": o.get("message")}),
            _ => json!(String::from_utf8_lossy(&answer).chars().take(500).collect::<String>()),
        });
        let ua = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("user-agent")).map(|(_, v)| v.clone());
        log.lock().expect("proxy log").push(json!({"app": app, "method": method, "path": target, "request": request, "status": status, "answer_id": answer_id, "refusal": refusal, "user_agent": ua}));
        if let Some(v) = version.lock().expect("version").clone() {
            for (k, value) in &mut answer_headers {
                if k.eq_ignore_ascii_case("x-application-version") {
                    *value = v.clone();
                }
            }
        }
        write!(out, "HTTP/1.1 {status} X\r\n")?;
        const FRAMING: [&str; 4] = ["content-length", "transfer-encoding", "connection", "content-encoding"];
        for (k, v) in answer_headers.iter().filter(|(k, _)| !FRAMING.iter().any(|f| k.eq_ignore_ascii_case(f))) {
            write!(out, "{k}: {v}\r\n")?;
        }
        write!(out, "Content-Length: {}\r\n\r\n", answer.len())?;
        out.write_all(&answer)?;
        out.flush()?;
        let close =
            headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close"));
        if close {
            break;
        }
    }
    Ok(())
}

/// A caps category: id, name, subcategories (id, name).
pub(crate) type Category = (u32, &'static str, &'static [(u32, &'static str)]);

/// Caps with the searching section of `tzcaps-all.xml` and these categories.
fn caps(cats: &[Category]) -> String {
    caps_from("tzcaps-all.xml", cats)
}

/// Caps with everything but the categories from `rig/pages/<base>`, and these categories.
pub(crate) fn caps_from(base: &str, cats: &[Category]) -> String {
    let all = page(base);
    let (head, rest) = all.split_once("  <categories>").unwrap_or_else(|| panic!("categories in {base}"));
    let (_, tail) = rest.split_once("</categories>").expect("end of categories");
    let mut out = format!("{head}  <categories>\n");
    for (id, name, subs) in cats {
        out += &format!("    <category id=\"{id}\" name=\"{name}\">");
        for (sid, sname) in *subs {
            out += &format!("<subcat id=\"{sid}\" name=\"{sname}\"/>");
        }
        out += "</category>\n";
    }
    out + "  </categories>" + tail
}

/// A Generic Torznab or Newznab site of the mock: its name, Prowlarr's implementation, caps.
pub(crate) struct Generic {
    pub name: &'static str,
    pub implementation: &'static str,
    pub caps: String,
}

pub(crate) fn generic_sites() -> Vec<Generic> {
    let all: &[Category] = &[
        (2000, "Movies", &[(2040, "HD")]),
        (3000, "Audio", &[(3010, "MP3")]),
        (5000, "TV", &[(5040, "HD")]),
        (7000, "Books", &[(7020, "EBook")]),
    ];
    let site = |name, implementation, caps| Generic { name, implementation, caps };
    vec![
        site("synctv", "Torznab", self::caps(&[(5000, "TV", &[(5040, "HD"), (5070, "Anime")])])),
        site("syncmovies", "Torznab", self::caps(&[(2000, "Movies", &[(2040, "HD")])])),
        site("syncaudio", "Torznab", self::caps(&[(3000, "Audio", &[(3010, "MP3")])])),
        site("syncnzb", "Newznab", page("nzcaps-main.xml")),
        site("syncall", "Torznab", self::caps(all)),
        site("syncoff", "Torznab", self::caps(all)),
        site("syncnew", "Torznab", self::caps(all)),
        site("syncnew2", "Torznab", self::caps(all)),
    ]
}

pub(crate) fn site_url(n: usize, name: &str) -> String {
    rig::Range::Sync.site_url(n + 1, name)
}

pub(crate) fn mock_site(g: &Generic) -> Value {
    let (query, feed) = match g.implementation {
        "Newznab" => (format!("t=caps&apikey={SITE_KEY}"), page("nz-items.xml")),
        _ => ("t=caps".to_string(), page("tz-small.xml")),
    };
    json!({"kind": "xml", "total": 0, "record": true,
        "routes": [{"path": "api", "query": query, "content_type": "application/xml", "body": g.caps}],
        "fallback": {"status": 200, "content_type": RSS, "body": feed}})
}

pub(crate) fn set_field(item: &mut Value, name: &str, value: Value) {
    let fields = item["fields"].as_array_mut().expect("fields");
    let names: Vec<String> = fields.iter().filter_map(|f| f["name"].as_str().map(str::to_string)).collect();
    let field =
        fields.iter_mut().find(|f| f["name"] == name).unwrap_or_else(|| panic!("no field {name} among {names:?}"));
    field["value"] = value;
}

struct Run {
    key: String,
    sonarr: Arr,
    radarr: Arr,
    log: Log,
    steps: Vec<Value>,
    /// Each app's entries as last recorded: a step records them only when they changed.
    last: [Value; 2],
}

impl Run {
    fn prowlarr(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let text = body.map(Value::to_string);
        let r = api(&rig::prowlarr_url(""), &self.key, method, path, text.as_deref());
        (
            r.status,
            serde_json::from_str(&r.body).unwrap_or_else(|_| json!(r.body.chars().take(1500).collect::<String>())),
        )
    }

    fn app(&self, name: &str) -> &Arr {
        if name == "sonarr" { &self.sonarr } else { &self.radarr }
    }

    /// The app's indexer entries as recorded: each field as `{name, value}` (the rest of a field
    /// is the app's schema), and without the app's links and labels.
    fn entries(&self, name: &str) -> Value {
        let app = self.app(name);
        let list = api(&app.url(""), &app.key, "GET", "/api/v3/indexer", None).json();
        Value::Array(list.as_array().expect("indexer list").iter().map(entry).collect())
    }

    fn settle(&self) -> Duration {
        settle(&self.key, &self.log)
    }

    /// One step: `act` runs its actions (each recorded with Prowlarr's or the app's answer),
    /// then the step settles and the apps' entries are recorded.
    fn step(&mut self, label: &str, act: impl FnOnce(&mut Run, &mut Vec<Value>)) {
        let from = self.log.lock().expect("log").len();
        let mark = log_mark();
        let mut actions = Vec::new();
        act(self, &mut actions);
        let settled = self.settle();
        let sent: Vec<Value> = self.log.lock().expect("log")[from..].to_vec();
        let hits: Vec<String> = mock_log_since(mark)
            .iter()
            .map(|e| format!("{} {}", e["site"].as_str().unwrap_or("?"), e["uri"].as_str().unwrap_or("?")))
            .collect();
        let (_, health) = self.prowlarr("GET", "/api/v1/health", None);
        let health: Vec<Value> = health
            .as_array()
            .map(|a| {
                a.iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect()
            })
            .unwrap_or_default();
        let (sonarr, radarr) = (self.entries("sonarr"), self.entries("radarr"));
        let summary = |v: &Value| {
            v.as_array()
                .map(|a| a.iter().map(|e| e["name"].as_str().unwrap_or("?").to_string()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        };
        eprintln!(
            "{label}: settled after {:.1} s; {} request(s) to the apps ({}); {} at the mock\n  sonarr: {}\n  radarr: {}",
            settled.as_secs_f64(),
            sent.len(),
            sent.iter()
                .map(|s| format!(
                    "{} {} {} -> {}",
                    s["app"].as_str().unwrap_or(""),
                    s["method"].as_str().unwrap_or(""),
                    s["path"].as_str().unwrap_or(""),
                    s["status"]
                ))
                .collect::<Vec<_>>()
                .join("; "),
            hits.len(),
            summary(&sonarr),
            summary(&radarr),
        );
        let mut changed = |n: usize, now: Value| -> Value {
            if now == self.last[n] {
                json!("unchanged")
            } else {
                self.last[n] = now.clone();
                now
            }
        };
        let (sonarr, radarr) = (changed(0, sonarr), changed(1, radarr));
        self.steps.push(json!({"step": label, "actions": actions, "settled_ms": settled.as_millis() as u64, "sent_to_apps": sent, "mock_requests": hits, "health": health, "sonarr": sonarr, "radarr": radarr}));
    }
}

/// Wait until Prowlarr (API key `key`) runs no command and has sent the apps nothing (`log`) for
/// `QUIET`; the time it took.
pub(crate) fn settle(key: &str, log: &Log) -> Duration {
    let started = Instant::now();
    let mut seen = log.lock().expect("log").len();
    let mut quiet_from = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now = log.lock().expect("log").len();
        let commands = api(&rig::prowlarr_url(""), key, "GET", "/api/v1/command", None).json();
        let busy = commands
            .as_array()
            .is_some_and(|a| a.iter().any(|c| matches!(c["status"].as_str(), Some("queued" | "started"))));
        if now != seen || busy {
            seen = now;
            quiet_from = Instant::now();
        } else if quiet_from.elapsed() >= QUIET {
            return started.elapsed() - QUIET;
        }
        assert!(started.elapsed() < SETTLE_LIMIT, "Prowlarr did not settle within {SETTLE_LIMIT:?}");
    }
}

/// JSON indented to depth 3 (the document, its lists, a step, a step's lists), each value below
/// on one line: one app entry or request a line.
pub(crate) fn layout(v: &Value, depth: usize, out: &mut String) {
    const PRETTY: usize = 3;
    let pad = |n: usize| "  ".repeat(n);
    match v {
        Value::Object(o) if depth < PRETTY && !o.is_empty() => {
            out.push_str("{\n");
            for (n, (k, v)) in o.iter().enumerate() {
                out.push_str(&format!("{}{}: ", pad(depth + 1), Value::String(k.clone())));
                layout(v, depth + 1, out);
                out.push_str(if n + 1 < o.len() { ",\n" } else { "\n" });
            }
            out.push_str(&format!("{}}}", pad(depth)));
        }
        Value::Array(a) if depth < PRETTY && !a.is_empty() => {
            out.push_str("[\n");
            for (n, v) in a.iter().enumerate() {
                out.push_str(&pad(depth + 1));
                layout(v, depth + 1, out);
                out.push_str(if n + 1 < a.len() { ",\n" } else { "\n" });
            }
            out.push_str(&format!("{}]", pad(depth)));
        }
        other => out.push_str(&other.to_string()),
    }
}

/// An app's indexer entry as recorded (see `Run::entries`).
pub(crate) fn entry(e: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, v) in e.as_object().expect("entry") {
        match k.as_str() {
            "fields" => {
                let fields = v
                    .as_array()
                    .expect("fields")
                    .iter()
                    .map(|f| json!({"name": f["name"], "value": f.get("value").cloned().unwrap_or(Value::Null)}))
                    .collect();
                out.insert(k.clone(), Value::Array(fields));
            }
            "infoLink" | "implementationName" | "message" | "presets" => {}
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// An action through Prowlarr's API, recorded with its answer (an indexer or application by its
/// id, name and the fields that matter here; anything else whole).
fn act(run: &Run, actions: &mut Vec<Value>, method: &str, path: &str, body: Option<Value>) -> Value {
    let (status, answer) = run.prowlarr(method, path, body.as_ref());
    eprintln!("  {method} {path} -> {status}");
    let kept = match &answer {
        Value::Object(o) if o.contains_key("implementation") => {
            json!({"id": o.get("id"), "name": o.get("name"), "enable": o.get("enable"), "syncLevel": o.get("syncLevel"), "appProfileId": o.get("appProfileId"), "tags": o.get("tags"), "priority": o.get("priority")})
        }
        Value::Object(o) if o.contains_key("message") => json!({"message": o["message"]}),
        other => other.clone(),
    };
    actions.push(json!({"via": "prowlarr", "method": method, "path": path, "status": status, "answer": kept}));
    answer
}

/// An action through an app's own API (as its user would), recorded with its status.
fn act_app(run: &Run, actions: &mut Vec<Value>, app: &str, method: &str, path: &str, body: Option<Value>) -> Value {
    let a = run.app(app);
    let r = api(&a.url(""), &a.key, method, path, body.as_ref().map(Value::to_string).as_deref());
    eprintln!("  {app} {method} {path} -> {}", r.status);
    let request = body.as_ref().map(entry);
    actions.push(json!({"via": app, "method": method, "path": path, "request": request, "status": r.status}));
    serde_json::from_str(&r.body).unwrap_or(Value::Null)
}

/// Change Prowlarr's indexer `id` with `change` and save it (`forceSave`: the step is about the
/// sync, not the indexer's test).
fn edit_indexer(run: &Run, actions: &mut Vec<Value>, id: u64, change: impl FnOnce(&mut Value)) {
    let (status, mut item) = run.prowlarr("GET", &format!("/api/v1/indexer/{id}"), None);
    assert_eq!(status, 200, "indexer {id}: {item}");
    change(&mut item);
    let answer = act(run, actions, "PUT", &format!("/api/v1/indexer/{id}?forceSave=true"), Some(item));
    assert_eq!(answer["id"].as_u64(), Some(id), "editing indexer {id}: {answer}");
}

fn edit_app(run: &Run, actions: &mut Vec<Value>, id: u64, change: impl FnOnce(&mut Value)) {
    let (status, mut item) = run.prowlarr("GET", &format!("/api/v1/applications/{id}"), None);
    assert_eq!(status, 200, "application {id}: {item}");
    change(&mut item);
    let answer = act(run, actions, "PUT", &format!("/api/v1/applications/{id}"), Some(item));
    assert_eq!(answer["id"].as_u64(), Some(id), "editing application {id}: {answer}");
}

/// The app's entry for Prowlarr's indexer `id` (its feed URL ends in `/{id}/`).
fn app_entry_for(run: &Run, app: &str, id: u64) -> Value {
    let a = run.app(app);
    let list = api(&a.url(""), &a.key, "GET", "/api/v3/indexer", None).json();
    let suffix = format!("{PROWLARR_URL}/{id}/");
    list.as_array()
        .and_then(|l| {
            l.iter().find(|e| {
                e["fields"]
                    .as_array()
                    .is_some_and(|f| f.iter().any(|f| f["name"] == "baseUrl" && f["value"] == suffix.as_str()))
            })
        })
        .cloned()
        .unwrap_or_else(|| panic!("{app} has no entry for Prowlarr's indexer {id}"))
}

fn full_sync(run: &Run, actions: &mut Vec<Value>) {
    act(run, actions, "POST", "/api/v1/command", Some(json!({"name": "ApplicationIndexerSync"})));
}

/// A user's own Torznab entry in an app, saved with `forceSave` (the app still refuses a feed
/// that fails): the request as recorded and the app's status.
pub(crate) fn user_entry(app: &Arr, name: &str, base_url: &str, key: &str, cats: &[u32]) -> (Value, u16) {
    let schema = api(&app.url(""), &app.key, "GET", &format!("{}/indexer/schema", app.api()), None).json();
    let mut item = schema
        .as_array()
        .and_then(|a| a.iter().find(|i| i["implementation"] == "Torznab"))
        .expect("Torznab in the app's schema")
        .clone();
    item["name"] = json!(name);
    item["enableRss"] = json!(true);
    item["enableAutomaticSearch"] = json!(true);
    item["enableInteractiveSearch"] = json!(true);
    set_field(&mut item, "baseUrl", json!(base_url));
    set_field(&mut item, "apiPath", json!("/api"));
    set_field(&mut item, "apiKey", json!(key));
    set_field(&mut item, "categories", json!(cats));
    let r =
        api(&app.url(""), &app.key, "POST", &format!("{}/indexer?forceSave=true", app.api()), Some(&item.to_string()));
    eprintln!("  {} POST the user's entry {name} -> {}", app.name, r.status);
    if r.status >= 300 {
        eprintln!("    {:.600}", r.body);
    }
    (entry(&item), r.status)
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/sync"));

    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let generic = generic_sites();
    for g in &generic {
        set_site(g.name, mock_site(g));
    }
    let prowlarr = arr::start_prowlarr(&cardigann);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/indexer/schema", None)
        .json()
        .as_array()
        .cloned()
        .expect("schema array");
    let (_, app_schema) = {
        let r = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/applications/schema", None);
        (r.status, r.json())
    };
    let (_, profiles) = {
        let r = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/appprofile", None);
        (r.status, r.json())
    };

    let log: Log = Arc::default();
    Proxy::start("sonarr", 18989, 8989, Arc::clone(&log));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let sonarr = rig::start_arr("sonarr", &rig::run_dir().join("sync/sonarr"), true);
    let radarr = rig::start_arr("radarr", &rig::run_dir().join("sync/radarr"), true);
    eprintln!("Sonarr {} and Radarr {} are up", sonarr.version, radarr.version);
    let mut run = Run { key: key.clone(), sonarr, radarr, log, steps: Vec::new(), last: [Value::Null, Value::Null] };

    // Prowlarr numbers indexers in the order added: 1 and 2 the Cardigann bench sites, then in
    // `generic_sites` order 3 synctv, 4 syncmovies, 5 syncaudio, 6 syncnzb, 7 syncall, 8 syncoff;
    // syncnew (9) and syncnew2 (10) come in later steps.
    let add_generic = |run: &Run, actions: &mut Vec<Value>, n: usize| {
        let g = &generic[n];
        let key = (g.implementation == "Newznab").then_some(SITE_KEY);
        let mut item =
            crate::compare_newznab::generic_item(&schema, g.implementation, g.name, &site_url(n, g.name), key, None);
        if g.name == "synctv" {
            item["priority"] = json!(10);
            set_field(&mut item, "torrentBaseSettings.seedRatio", json!(2.5));
            set_field(&mut item, "torrentBaseSettings.seedTime", json!(60));
            set_field(&mut item, "torrentBaseSettings.packSeedTime", json!(120));
            set_field(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(3));
        }
        if g.name == "syncoff" {
            item["enable"] = json!(false);
        }
        let answer = act(run, actions, "POST", "/api/v1/indexer?forceSave=true", Some(item));
        assert_eq!(answer["id"].as_u64(), Some(n as u64 + 3), "Prowlarr's id for {}: {answer}", g.name);
    };
    run.step("indexers added, no apps yet", |run, actions| {
        for n in 0..6 {
            add_generic(run, actions, n);
        }
    });
    run.step("the user's own entries in Sonarr", |run, actions| {
        // Indexer 8 is disabled: an id Prowlarr does not have at all cannot be saved, the app's
        // caps request fails.
        let entries = [
            ("Mine (Prowlarr)", format!("{PROWLARR_URL}/7/"), run.key.clone(), vec![5000, 5040]),
            ("Direct", site_url(4, "syncall"), String::new(), vec![5000]),
            ("Disabled (Prowlarr)", format!("{PROWLARR_URL}/8/"), run.key.clone(), vec![5000]),
        ];
        for (name, url, key, cats) in entries {
            let (request, status) = user_entry(&run.sonarr, name, &url, &key, &cats);
            actions.push(json!({"via": "sonarr", "method": "POST", "path": "/api/v3/indexer?forceSave=true", "request": request, "status": status}));
        }
    });
    let app_item = |implementation: &str, port: u16, app_key: &str| -> Value {
        let mut item = app_schema
            .as_array()
            .and_then(|a| a.iter().find(|i| i["implementation"] == implementation))
            .expect("app in Prowlarr's schema")
            .clone();
        item["name"] = json!(implementation);
        item["syncLevel"] = json!("fullSync");
        set_field(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut item, "baseUrl", json!(format!("http://127.0.0.1:{port}")));
        set_field(&mut item, "apiKey", json!(app_key));
        item
    };
    let (sonarr_key, radarr_key) = (run.sonarr.key.clone(), run.radarr.key.clone());
    run.step("Sonarr added (full sync)", |run, actions| {
        let a = act(run, actions, "POST", "/api/v1/applications", Some(app_item("Sonarr", 18989, &sonarr_key)));
        assert_eq!(a["id"].as_u64(), Some(1), "Sonarr: {a}");
    });
    run.step("Radarr added (full sync)", |run, actions| {
        let a = act(run, actions, "POST", "/api/v1/applications", Some(app_item("Radarr", 17878, &radarr_key)));
        assert_eq!(a["id"].as_u64(), Some(2), "Radarr: {a}");
    });
    run.step("indexer 3 renamed, priority 5", |run, actions| {
        edit_indexer(run, actions, 3, |i| {
            i["name"] = json!("synctv renamed");
            i["priority"] = json!(5);
        });
    });
    run.step("indexer 4 disabled", |run, actions| edit_indexer(run, actions, 4, |i| i["enable"] = json!(false)));
    run.step("indexer 4 enabled again", |run, actions| edit_indexer(run, actions, 4, |i| i["enable"] = json!(true)));
    run.step("sync profile on indexer 7 (interactive only, 7 seeders)", |run, actions| {
        let p = act(run, actions, "POST", "/api/v1/appprofile", Some(json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7})));
        let profile = p["id"].as_u64().expect("profile id");
        edit_indexer(run, actions, 7, |i| i["appProfileId"] = json!(profile));
    });
    run.step("indexer 3's seed settings changed", |run, actions| {
        edit_indexer(run, actions, 3, |i| {
            set_field(i, "torrentBaseSettings.seedRatio", json!(1.0));
            set_field(i, "torrentBaseSettings.seedTime", Value::Null);
            set_field(i, "torrentBaseSettings.packSeedTime", json!(30));
            set_field(i, "torrentBaseSettings.appMinimumSeeders", Value::Null);
        });
    });
    run.step("indexer 6 deleted", |run, actions| {
        act(run, actions, "DELETE", "/api/v1/indexer/6", None);
    });
    run.step("Sonarr's entry for indexer 3 edited in Sonarr, then a full sync", |run, actions| {
        let mut e = app_entry_for(run, "sonarr", 3);
        let id = e["id"].as_u64().expect("id");
        e["name"] = json!("edited in Sonarr");
        e["priority"] = json!(50);
        e["enableRss"] = json!(false);
        set_field(&mut e, "categories", json!([5040]));
        act_app(run, actions, "sonarr", "PUT", &format!("/api/v3/indexer/{id}?forceSave=true"), Some(e));
        full_sync(run, actions);
    });
    run.step("Radarr's entry for indexer 4 deleted in Radarr, then a full sync", |run, actions| {
        let id = app_entry_for(run, "radarr", 4)["id"].as_u64().expect("id");
        act_app(run, actions, "radarr", "DELETE", &format!("/api/v3/indexer/{id}"), None);
        full_sync(run, actions);
    });
    run.step("a full sync with nothing changed", |run, actions| full_sync(run, actions));
    run.step("Radarr set to add and remove only", |run, actions| {
        edit_app(run, actions, 2, |a| a["syncLevel"] = json!("addOnly"))
    });
    run.step("add and remove only: indexer 7 renamed", |run, actions| {
        edit_indexer(run, actions, 7, |i| i["name"] = json!("syncall renamed"))
    });
    run.step("add and remove only: indexer 9 added", |run, actions| add_generic(run, actions, 6));
    run.step("add and remove only: indexer 9 deleted", |run, actions| {
        act(run, actions, "DELETE", "/api/v1/indexer/9", None);
    });
    run.step("add and remove only: a full sync", |run, actions| full_sync(run, actions));
    run.step("Sonarr set to disabled, indexer 10 added", |run, actions| {
        edit_app(run, actions, 1, |a| a["syncLevel"] = json!("disabled"));
        add_generic(run, actions, 7);
    });
    run.step("Sonarr set to full sync again", |run, actions| {
        edit_app(run, actions, 1, |a| a["syncLevel"] = json!("fullSync"))
    });
    run.step("Sonarr tagged", |run, actions| {
        let t = act(run, actions, "POST", "/api/v1/tag", Some(json!({"label": "synced"})));
        let tag = t["id"].as_u64().expect("tag id");
        edit_app(run, actions, 1, |a| a["tags"] = json!([tag]));
    });
    run.step("Sonarr tagged: a full sync", |run, actions| full_sync(run, actions));
    run.step("indexer 3 given Sonarr's tag", |run, actions| {
        let (_, tags) = run.prowlarr("GET", "/api/v1/tag", None);
        let tag = tags
            .as_array()
            .and_then(|a| a.iter().find(|t| t["label"] == "synced"))
            .and_then(|t| t["id"].as_u64())
            .expect("tag");
        edit_indexer(run, actions, 3, |i| i["tags"] = json!([tag]));
    });
    run.step("indexer 3 tagged: a full sync", |run, actions| full_sync(run, actions));
    run.step("Radarr: full sync, sync categories 2040 only", |run, actions| {
        edit_app(run, actions, 2, |a| {
            a["syncLevel"] = json!("fullSync");
            set_field(a, "syncCategories", json!([2040]));
        });
    });
    run.step("Radarr removed from Prowlarr", |run, actions| {
        act(run, actions, "DELETE", "/api/v1/applications/2", None);
    });

    let kept_schema: Vec<Value> = app_schema
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|i| matches!(i["implementation"].as_str(), Some("Sonarr" | "Radarr")))
                .map(|i| json!({"implementation": i["implementation"], "syncLevel": i["syncLevel"], "fields": i["fields"].as_array().map(|f| f.iter().map(|f| json!({"name": f["name"], "value": f.get("value").cloned().unwrap_or(Value::Null)})).collect::<Vec<_>>())}))
                .collect()
        })
        .unwrap_or_default();
    let sites: Vec<Value> = cardigann
        .iter()
        .map(|s| json!({"prowlarr_id": s.id, "name": s.name, "kind": format!("cardigann {}", s.kind), "url": s.url}))
        .chain(generic.iter().enumerate().map(|(n, g)| json!({"prowlarr_id": n + 3, "name": g.name, "kind": g.implementation, "url": site_url(n, g.name), "caps": g.caps})))
        .collect();
    let doc = json!({
        "prowlarr": version,
        "sonarr": run.sonarr.version,
        "radarr": run.radarr.version,
        "prowlarr_url": PROWLARR_URL,
        "app_schema": kept_schema,
        "app_profiles": profiles,
        "sites": sites,
        "steps": run.steps,
    });
    let mut text = String::new();
    layout(&doc, 0, &mut text);
    let text = text
        .replace(&key, "{PROWLARR_KEY}")
        .replace(&run.sonarr.key, "{SONARR_KEY}")
        .replace(&run.radarr.key, "{RADARR_KEY}");
    std::fs::create_dir_all(&dir).expect("golden dir");
    std::fs::write(dir.join("sync.json"), text + "\n").expect("write golden");
    eprintln!("\nwritten to {}", dir.join("sync.json").display());
    true
}

/// Prowlarr's recorded sync (the golden of [`run`]) replayed through dredgr's planner
/// (`dredgr_server::sync::plan`): before each step, each app's entries as recorded (the step's
/// own edits in the app applied), dredgr's indexers and apps as the step leaves Prowlarr's; the
/// writes dredgr plans must be the writes Prowlarr sent (POST, PUT, DELETE; a PUT the app refused
/// and Prowlarr sent again with `forceSave` counts once), but for the differences
/// `verify/EXPLAINED.toml` declares: names (a name the user gave is kept), an app's tags
/// applied by the step that sets them, the list read once (GETs are not compared). The driver
/// ([`replay::steps`]) is shared with `compare_syncmore`'s replay (Lidarr and Whisparr).
#[cfg(test)]
pub(crate) mod replay {
    use dredgr_server::sync::{self, App, AppKind, Indexer, Level, Op, Profile, Protocol};
    use serde_json::{Value, json};

    use crate::rig;

    /// A golden of the pinned Prowlarr's `sync/` folder.
    pub(crate) fn golden(file: &str, command: &str) -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/sync/{file}"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare {command}`", path.display())),
        )
        .expect("json")
    }

    /// The standard categories of a site's caps as dredgr reads them: a Cardigann bench site's
    /// definition, or a Generic site's caps document.
    fn categories(site: &Value) -> Vec<u32> {
        let name = site["name"].as_str().expect("name");
        match site["kind"].as_str().expect("kind") {
            k if k.starts_with("cardigann ") => {
                let path = rig::root().join(format!("rig/defs/dredgrbench{}.yml", &k["cardigann ".len()..]));
                let loaded = dredgr_engine::definition::load(&std::fs::read_to_string(&path).expect("definition"));
                let def = loaded.definition.expect("a definition");
                sync::caps_categories(&dredgr_engine::categories::CategoryMap::new(&def.caps))
            }
            k => {
                let protocol = if k == "Newznab" {
                    dredgr_engine::newznab::Protocol::Usenet
                } else {
                    dredgr_engine::newznab::Protocol::Torrent
                };
                let resp = dredgr_engine::search::Response {
                    status: 200,
                    headers: vec![],
                    body: site["caps"].as_str().expect("caps").as_bytes().to_vec(),
                };
                let caps = dredgr_engine::newznab::Caps::parse(&resp, "http://site/api", protocol)
                    .unwrap_or_else(|e| panic!("{name}'s caps: {e:?}"));
                sync::caps_categories(&caps.map)
            }
        }
    }

    fn app_setting<'a>(golden: &'a Value, implementation: &str, name: &str) -> &'a Value {
        let app = golden["app_schema"]
            .as_array()
            .expect("app_schema")
            .iter()
            .find(|a| a["implementation"] == implementation)
            .expect("app in the schema");
        let f = app["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("{implementation} has no {name}"));
        &f["value"]
    }

    fn numbers(v: &Value) -> Vec<u32> {
        v.as_array().map(|a| a.iter().filter_map(|n| n.as_u64().map(|n| n as u32)).collect()).unwrap_or_default()
    }

    /// A value as compared: numbers by value, number lists as sorted sets.
    fn norm(v: &Value) -> Value {
        match v {
            Value::Number(n) => json!(n.as_f64()),
            Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_number) => {
                let mut n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                n.sort_by(f64::total_cmp);
                n.dedup();
                json!(n)
            }
            Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
            other => other.clone(),
        }
    }

    /// Named values, sorted by name.
    type Named = Vec<(String, Value)>;

    /// An entry as compared: its top-level values (`fields` apart) and its fields by name.
    fn shape(e: &Value) -> (Named, Named) {
        let mut top: Named = e
            .as_object()
            .expect("entry")
            .iter()
            .filter(|(k, _)| *k != "fields")
            .map(|(k, v)| (k.clone(), norm(v)))
            .collect();
        top.sort_by(|a, b| a.0.cmp(&b.0));
        let mut fields: Named = e["fields"]
            .as_array()
            .map(|a| a.iter().map(|f| (f["name"].as_str().unwrap_or("").to_string(), norm(&f["value"]))).collect())
            .unwrap_or_default();
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        (top, fields)
    }

    /// The values of `want` that `got` holds otherwise (each top-level key and field of `want`;
    /// a masked key in `got` stands for any key).
    fn differences(want: &Value, got: &Value) -> Vec<String> {
        let (wt, wf) = shape(want);
        let (gt, gf) = shape(got);
        let mut out = Vec::new();
        for (k, v) in &wt {
            let g = gt.iter().find(|(gk, _)| gk == k).map(|(_, g)| g);
            if g != Some(v) {
                out.push(format!("{k}: Prowlarr {v}, dredgr {}", g.map_or("none".into(), Value::to_string)));
            }
        }
        for (k, v) in &wf {
            let g = gf.iter().find(|(gk, _)| gk == k).map(|(_, g)| g);
            if g != Some(v) && !(k == "apiKey" && g.and_then(Value::as_str) == Some("********")) {
                out.push(format!("field {k}: Prowlarr {v}, dredgr {}", g.map_or("none".into(), Value::to_string)));
            }
        }
        out
    }

    fn id_of(path: &str) -> u64 {
        path.split('?')
            .next()
            .and_then(|p| p.rsplit('/').next())
            .and_then(|i| i.parse().ok())
            .unwrap_or_else(|| panic!("no id in {path}"))
    }

    /// Names in dredgr's world: a name the user gave (`kept`) stays, Prowlarr's suffix is
    /// dredgr's.
    fn rename(e: &mut Value, kept: &[(&str, u64, String)], app: &str) {
        let id = e["id"].as_u64().unwrap_or(0);
        if let Some((_, _, n)) = kept.iter().find(|(a, i, _)| *a == app && *i == id && id != 0) {
            e["name"] = json!(n);
        } else if let Some(base) = e["name"].as_str().and_then(|n| n.strip_suffix(" (Prowlarr)")) {
            e["name"] = json!(format!("{base}{}", sync::SUFFIX));
        }
    }

    /// The writes Prowlarr sent `app` in `step`, a PUT sent again with `forceSave` once (the last).
    fn writes(step: &Value, app: &str) -> Vec<(String, u64, Value)> {
        let mut out: Vec<(String, u64, Value)> = Vec::new();
        for r in step["sent_to_apps"].as_array().expect("sent_to_apps").iter().filter(|r| r["app"] == app) {
            let (method, path) = (r["method"].as_str().expect("method"), r["path"].as_str().expect("path"));
            match method {
                "GET" => {}
                "POST" if path.split('?').next().is_some_and(|p| p.ends_with("/indexer/test")) => {}
                "POST" => out.push(("POST".into(), 0, r["request"].clone())),
                "PUT" | "DELETE" => {
                    let id = id_of(path);
                    out.retain(|(m, i, _)| !(m == method && *i == id));
                    out.push((method.into(), id, r["request"].clone()));
                }
                other => panic!("{other} {path}"),
            }
        }
        out
    }

    /// Prowlarr's first add of each kind to `app`: the app's schema entry with Prowlarr's values
    /// (dredgr's overwrite them), where a golden lacks the app's own schema.
    pub(crate) fn first_adds(golden: &Value, app: &str) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for s in golden["steps"].as_array().expect("steps") {
            for (_, _, body) in writes(s, app).into_iter().filter(|(m, _, _)| m == "POST") {
                if !out.iter().any(|o| o["implementation"] == body["implementation"]) {
                    out.push(body);
                }
            }
        }
        out
    }

    /// dredgr's indexers and the two apps, as the steps leave Prowlarr's.
    pub(crate) struct World<'g> {
        golden: &'g Value,
        pub indexers: Vec<Indexer>,
        pub apps: [Option<App>; 2],
        /// The values a run gives an indexer when it adds it (`compare_*::run`'s).
        added: fn(&mut Indexer),
    }

    impl World<'_> {
        fn site(&self, id: u64) -> &Value {
            self.golden["sites"]
                .as_array()
                .expect("sites")
                .iter()
                .find(|s| s["prowlarr_id"] == id)
                .unwrap_or_else(|| panic!("site {id}"))
        }

        /// The golden's site `id` added, as the run adds it.
        pub(crate) fn add(&mut self, id: u64) {
            let s = self.site(id);
            let mut ix = Indexer {
                id,
                name: s["name"].as_str().expect("name").into(),
                enabled: true,
                protocol: if s["kind"] == "Newznab" { Protocol::Usenet } else { Protocol::Torrent },
                priority: 25,
                categories: Some(categories(s)),
                tags: vec![],
                profile: Profile::default(),
                minimum_seeders: None,
                seed_ratio: None,
                seed_time: None,
                pack_seed_time: None,
            };
            (self.added)(&mut ix);
            self.indexers.push(ix);
        }

        pub(crate) fn ix(&mut self, id: u64) -> &mut Indexer {
            self.indexers.iter_mut().find(|i| i.id == id).unwrap_or_else(|| panic!("indexer {id}"))
        }

        /// The site's categories as dredgr reads them.
        pub(crate) fn categories(&self, id: u64) -> Vec<u32> {
            categories(self.site(id))
        }

        /// As dredgr has it when a Generic indexer is disabled: the change rebuilt it, and a
        /// disabled indexer's sync does not fetch its caps: its categories unknown, the
        /// entries' own kept.
        pub(crate) fn disable(&mut self, id: u64) {
            let i = self.ix(id);
            (i.enabled, i.categories) = (false, None);
        }

        pub(crate) fn enable(&mut self, id: u64) {
            let categories = self.categories(id);
            let i = self.ix(id);
            (i.enabled, i.categories) = (true, Some(categories));
        }

        /// App `implementation` (`Sonarr`, `Lidarr`, ...) as Prowlarr's app schema has it by
        /// default, at full sync.
        pub(crate) fn app(&self, kind: AppKind) -> App {
            let (golden, i) = (self.golden, kind.name());
            let sonarr = kind == AppKind::Sonarr;
            App {
                kind,
                level: Level::Full,
                dredgr_url: golden["prowlarr_url"].as_str().expect("prowlarr_url").to_string(),
                api_key: "{PROWLARR_KEY}".into(),
                sync_categories: numbers(app_setting(golden, i, "syncCategories")),
                anime_categories: if sonarr { numbers(app_setting(golden, i, "animeSyncCategories")) } else { vec![] },
                anime_standard_format_search: sonarr && app_setting(golden, i, "syncAnimeStandardFormatSearch") == true,
                reject_blocklisted: app_setting(golden, i, "syncRejectBlocklistedTorrentHashesWhileGrabbing") == true,
                tags: vec![],
            }
        }
    }

    /// Replay `golden`'s steps for its two apps (`names`, as the golden's keys, in their
    /// `World::apps` order) with `schemas` the apps' indexer schemas; `change` brings the world
    /// to what each step leaves (by its label), starting from `first` indexers. The number of
    /// writes whose values were compared.
    pub(crate) fn steps(
        golden: &Value,
        names: [&str; 2],
        schemas: [Vec<Value>; 2],
        first: &[u64],
        added: fn(&mut Indexer),
        mut change: impl FnMut(&str, &mut World<'_>),
    ) -> usize {
        let url = golden["prowlarr_url"].as_str().expect("prowlarr_url").to_string();
        let mut world = World { golden, indexers: Vec::new(), apps: [None, None], added };
        for &id in first {
            world.add(id);
        }
        let steps = golden["steps"].as_array().expect("steps");
        let mut lists: [Vec<Value>; 2] = [vec![], vec![]];
        let mut kept: Vec<(&str, u64, String)> = Vec::new();
        let (mut compared, mut targets) = (0, 0);
        for step in steps {
            let label = step["step"].as_str().expect("step");
            let tags_before: [Vec<u64>; 2] =
                [0, 1].map(|a| world.apps[a].as_ref().map(|x| x.tags.clone()).unwrap_or_default());
            change(label, &mut world);
            for (a, name) in names.into_iter().enumerate() {
                let mut actual = lists[a].clone();
                for act in step["actions"].as_array().expect("actions").iter().filter(|x| x["via"] == name) {
                    let (method, path) = (act["method"].as_str().expect("method"), act["path"].as_str().expect("path"));
                    match method {
                        "PUT" => {
                            let id = id_of(path);
                            let e = actual.iter_mut().find(|e| e["id"] == id).expect("edited entry");
                            *e = act["request"].clone();
                            kept.push((name, id, act["request"]["name"].as_str().expect("name").to_string()));
                        }
                        "DELETE" => actual.retain(|e| e["id"] != id_of(path)),
                        _ => {}
                    }
                }
                if let Value::Array(after) = &step[name] {
                    lists[a] = after.clone();
                }
                if label.starts_with("the user's own entries in ") && a == 0 {
                    kept.extend(
                        lists[a].iter().map(|e| {
                            (name, e["id"].as_u64().expect("id"), e["name"].as_str().expect("name").to_string())
                        }),
                    );
                }
                let Some(app) = world.apps[a].as_ref() else { continue };
                for e in &mut actual {
                    rename(e, &kept, name);
                }
                let mut want = writes(step, name);
                for (_, _, body) in &mut want {
                    if body.is_object() {
                        rename(body, &kept, name);
                    }
                }
                // Declared (EXPLAINED.toml): an app's tags apply when they are set: the entries
                // of indexers without them are deleted at once, where Prowlarr deletes them at
                // its next full sync. (There the entries are Prowlarr's, still there, and dredgr
                // plans the same deletes again.)
                let tags_just_set = tags_before[a].is_empty() && !app.tags.is_empty();
                if tags_just_set {
                    for e in &actual {
                        let Some(ix) = sync::field(e, "baseUrl")
                            .and_then(Value::as_str)
                            .and_then(|u| u.strip_prefix(&format!("{url}/")))
                            .and_then(|r| r.trim_end_matches('/').parse::<u64>().ok())
                        else {
                            continue;
                        };
                        let untagged = world
                            .indexers
                            .iter()
                            .find(|i| i.id == ix)
                            .is_none_or(|i| !i.tags.iter().any(|t| app.tags.contains(t)));
                        let id = e["id"].as_u64().expect("id");
                        if untagged && !want.iter().any(|(m, i, _)| m == "DELETE" && *i == id) {
                            want.push(("DELETE".into(), id, Value::Null));
                        }
                    }
                }
                let changes_nothing_here = |id: &u64, body: &Value| {
                    actual.iter().find(|e| e["id"] == *id).is_some_and(|e| differences(body, e).is_empty())
                };
                want.retain(|(m, id, body)| m != "PUT" || !changes_nothing_here(id, body));
                if app.level != Level::Disabled && !tags_just_set {
                    let held = |ix: &Indexer| {
                        lists[a].iter().any(|e| {
                            sync::field(e, "baseUrl")
                                .and_then(Value::as_str)
                                .is_some_and(|u| u.trim_end_matches('/') == format!("{url}/{}", ix.id))
                        })
                    };
                    let want: Vec<u64> =
                        world.indexers.iter().filter(|ix| ix.enabled && held(ix)).map(|ix| ix.id).collect();
                    let got: Vec<u64> = world.indexers.iter().filter(|ix| app.sends(ix)).map(|ix| ix.id).collect();
                    assert_eq!(got, want, "{label}, {name}: where the indexers go (dredgr, Prowlarr)");
                    targets += 1;
                }
                let plan = sync::plan(app, &world.indexers, &actual, &schemas[a], &[]);
                assert!(plan.problems.is_empty(), "{label}, {name}: {:?}", plan.problems);
                let mut got: Vec<(String, u64, Value)> = plan
                    .ops
                    .iter()
                    .map(|op| match op {
                        Op::Add { entry, .. } => ("POST".to_string(), 0, entry.clone()),
                        Op::Update { id, entry, .. } => ("PUT".to_string(), *id, entry.clone()),
                        Op::Delete { id, .. } => ("DELETE".to_string(), *id, Value::Null),
                    })
                    .collect();
                let key = |w: &(String, u64, Value)| {
                    (w.0.clone(), w.1, sync::field(&w.2, "baseUrl").and_then(Value::as_str).unwrap_or("").to_string())
                };
                want.sort_by_key(key);
                got.sort_by_key(key);
                let brief = |w: &[(String, u64, Value)]| {
                    w.iter().map(|w| format!("{} {} {}", w.0, w.1, key(w).2)).collect::<Vec<_>>()
                };
                assert_eq!(brief(&got), brief(&want), "{label}, {name}: the writes (dredgr, Prowlarr)");
                for (g, w) in got.iter().zip(&want) {
                    if w.0 == "DELETE" {
                        continue;
                    }
                    let d = differences(&w.2, &g.2);
                    assert!(d.is_empty(), "{label}, {name}: {} {} {}: {d:#?}", w.0, w.1, key(w).2);
                    compared += 1;
                }
            }
        }
        assert!(targets >= 30, "{targets} steps' targets compared");
        compared
    }

    #[test]
    fn prowlarrs_sync_steps_plan_the_same_writes() {
        let golden = golden("sync.json", "sync");
        let schemas = [first_adds(&golden, "sonarr"), first_adds(&golden, "radarr")];
        let added = |ix: &mut Indexer| match ix.name.as_str() {
            "synctv" => {
                ix.priority = 10;
                (ix.seed_ratio, ix.seed_time, ix.pack_seed_time, ix.minimum_seeders) =
                    (Some(2.5), Some(60), Some(120), Some(3));
            }
            "syncoff" => ix.enabled = false,
            _ => {}
        };
        let compared = steps(&golden, ["sonarr", "radarr"], schemas, &[1, 2], added, |label, w| match label {
            "indexers added, no apps yet" => (3..=8).for_each(|id| w.add(id)),
            "the user's own entries in Sonarr" => {}
            "Sonarr added (full sync)" => w.apps[0] = Some(w.app(AppKind::Sonarr)),
            "Radarr added (full sync)" => w.apps[1] = Some(w.app(AppKind::Radarr)),
            "indexer 3 renamed, priority 5" => {
                let i = w.ix(3);
                (i.name, i.priority) = ("synctv renamed".into(), 5);
            }
            "indexer 4 disabled" => w.disable(4),
            "indexer 4 enabled again" => w.enable(4),
            "sync profile on indexer 7 (interactive only, 7 seeders)" => {
                w.ix(7).profile = Profile { rss: false, automatic: false, interactive: true, minimum_seeders: 7 }
            }
            "indexer 3's seed settings changed" => {
                let i = w.ix(3);
                (i.seed_ratio, i.seed_time, i.pack_seed_time, i.minimum_seeders) = (Some(1.0), None, Some(30), None);
            }
            "indexer 6 deleted" => w.indexers.retain(|i| i.id != 6),
            "Sonarr's entry for indexer 3 edited in Sonarr, then a full sync"
            | "Radarr's entry for indexer 4 deleted in Radarr, then a full sync"
            | "a full sync with nothing changed"
            | "add and remove only: a full sync"
            | "Sonarr tagged: a full sync"
            | "indexer 3 tagged: a full sync" => {}
            "Radarr set to add and remove only" => w.apps[1].as_mut().expect("radarr").level = Level::AddOnly,
            "add and remove only: indexer 7 renamed" => w.ix(7).name = "syncall renamed".into(),
            "add and remove only: indexer 9 added" => w.add(9),
            "add and remove only: indexer 9 deleted" => w.indexers.retain(|i| i.id != 9),
            "Sonarr set to disabled, indexer 10 added" => {
                w.apps[0].as_mut().expect("sonarr").level = Level::Disabled;
                w.add(10);
            }
            "Sonarr set to full sync again" => w.apps[0].as_mut().expect("sonarr").level = Level::Full,
            "Sonarr tagged" => w.apps[0].as_mut().expect("sonarr").tags = vec![1],
            "indexer 3 given Sonarr's tag" => w.ix(3).tags = vec![1],
            "Radarr: full sync, sync categories 2040 only" => {
                let r = w.apps[1].as_mut().expect("radarr");
                (r.level, r.sync_categories) = (Level::Full, vec![2040]);
            }
            "Radarr removed from Prowlarr" => w.apps[1] = None,
            other => panic!("a step this replay does not know: {other} (re-recorded? model it here)"),
        });
        assert!(
            compared >= 26,
            "{compared} writes compared: every POST and PUT of the golden but the one PUT dredgr does not send"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxy_reads_requests_with_either_body_framing() {
        let wire = b"PUT /api/v3/indexer/1 HTTP/1.1\r\nHost: x\r\nContent-Length: 7\r\n\r\n{\"a\":1}\r\nPOST /api/v3/indexer HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"b\"\r\n3;ext=1\r\n:2}\r\n0\r\n\r\nGET /api/v3/indexer HTTP/1.1\r\n\r\n";
        let mut reader = BufReader::new(&wire[..]);
        let (m, t, h, b) = read_request(&mut reader).expect("read").expect("first");
        assert_eq!((m.as_str(), t.as_str(), b.as_slice()), ("PUT", "/api/v3/indexer/1", &b"{\"a\":1}"[..]));
        assert_eq!(h[0], ("Host".to_string(), "x".to_string()));
        let (m, _, _, b) = read_request(&mut reader).expect("read").expect("second");
        assert_eq!((m.as_str(), b.as_slice()), ("POST", &b"{\"b\":2}"[..]));
        let (m, _, _, b) = read_request(&mut reader).expect("read").expect("third");
        assert_eq!((m.as_str(), b.len()), ("GET", 0));
        assert!(read_request(&mut reader).expect("read").is_none());
    }

    #[test]
    fn the_layout_is_json_of_the_same_value() {
        let v = json!({"a": [1, {"b": [2, 3], "c": {}}], "d": {"e": {"f": {"g": [4]}}, "h": []}, "i": "j\n\"k\""});
        let mut text = String::new();
        layout(&v, 0, &mut text);
        assert_eq!(serde_json::from_str::<Value>(&text).expect("json"), v);
        assert!(text.contains("\n      {\"g\":[4]}") || text.contains("\"f\": {\"g\":[4]}"), "{text}");
    }

    /// The recorded golden: keys scrubbed (no 32-hex-digit run anywhere, the apps' keys as
    /// placeholders), every step with both apps' entries (a list, or "unchanged" after a list).
    #[test]
    fn the_golden_is_scrubbed_and_complete() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/sync/sync.json"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare sync`", path.display()));
        let hex_run = text.as_bytes().split(|b| !b.is_ascii_hexdigit()).map(<[u8]>::len).max().unwrap_or(0);
        assert!(hex_run < 32, "a {hex_run}-digit hex run in the golden: an API key left in?");
        assert!(
            text.contains("{PROWLARR_KEY}"),
            "Prowlarr's key is written into the apps' entries: its placeholder must be there"
        );
        let doc: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(doc["prowlarr"], version.as_str());
        let steps = doc["steps"].as_array().expect("steps");
        assert!(steps.len() >= 20, "{} steps", steps.len());
        for app in ["sonarr", "radarr"] {
            let mut seen = false;
            for s in steps {
                match &s[app] {
                    Value::Array(_) => seen = true,
                    Value::String(u) if u == "unchanged" => {
                        assert!(seen, "{app}: \"unchanged\" before any list in {}", s["step"])
                    }
                    other => panic!("{app} in {}: {other}", s["step"]),
                }
            }
        }
    }
}
