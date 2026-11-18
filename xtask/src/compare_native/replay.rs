//! The native goldens replayed through dredgr's server in process (NT-a2, D-236): every group's
//! site played from the tracker's model (the mock's route and session rules, here in a small
//! local server), an indexer of dredgr's native tracker with the group's settings, and each
//! search, caps request and grab of the group asked of dredgr as Prowlarr was asked. What must
//! be equal: the status, the feed's items (every value and the order), the caps document, the
//! grabbed file, and the searches the site got. Declared differences only:
//!
//! - **Logins** (EXPLAINED `native-login-first`): dredgr logs in before a search when it holds
//!   no token, where Prowlarr searches with a bare `Bearer`, is turned away and logs in. So the
//!   site's search requests are compared without those Prowlarr sent with no token and the site
//!   turned away, and dredgr never logs in more often than Prowlarr in a group.
//! - **Adds and tests** go through the native API (NT-a2b): not replayed here. What an add that
//!   Prowlarr saved leaves behind, a token from the site as it was then, is had by a search of
//!   dredgr's on that site (`q=` empty, not compared), so later searches start as Prowlarr's did.
//! - **Ids that are not numbers** ([`DIFFERENT`]): Prowlarr's API refuses them for every indexer
//!   (400); dredgr's API takes them (After v1).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::{Group, Step, Tracker};
use crate::compare::{Item, diff_items, feed_items};
use crate::rig;

/// Search cases whose answer differs from Prowlarr's on purpose: (group, case, why).
const DIFFERENT: &[(&str, &str, &str)] = &[
    ("terms-b", "movie-imdb-bad", "Prowlarr's API refuses an IMDb id that is not a number (400, every indexer); dredgr's takes it (After v1)"),
    ("terms-b", "movie-tmdb-bad", "Prowlarr's API refuses a TMDb id that is not a number (400, every indexer); dredgr's takes it (After v1)"),
    ("terms-b", "tv-tvdb-bad", "Prowlarr's API refuses a TVDb id that is not a number (400, every indexer); dredgr's takes it (After v1)"),
    ("terms-b", "tv-season-text", "Prowlarr's API refuses a season that is not a number (400, every indexer); dredgr's takes it (After v1)"),
];

/// A request the local site got.
#[derive(Clone, Debug)]
struct Asked {
    method: String,
    uri: String,
    headers: Vec<(String, String)>,
    body: String,
    status: u16,
}

/// The local site: the model it plays now and what it was asked.
#[derive(Default)]
struct Site {
    model: Mutex<Value>,
    asked: Mutex<Vec<Asked>>,
}

impl Site {
    /// The answer of the model to a request, as the mock gives it: the first route of that path
    /// (and method, when the route names one); without the session (its header) the logged-out
    /// answer where the route needs it, or no route matched.
    fn answer(&self, method: &str, target: &str, headers: &[(String, String)]) -> (u16, String, Vec<u8>) {
        let model = self.model.lock().unwrap().clone();
        let path = target.trim_start_matches('/').split('?').next().unwrap_or("");
        let route = model["routes"].as_array().into_iter().flatten().find(|r| r["path"] == path && r["method"].as_str().is_none_or(|m| m.eq_ignore_ascii_case(method)));
        let session = &model["session"];
        let holds = session["header"].as_array().is_some_and(|h| {
            let (name, want) = (h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or(""));
            headers.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && v == want)
        });
        let pick = |r: &Value| (r["status"].as_u64().unwrap_or(200) as u16, r["content_type"].as_str().unwrap_or("text/html; charset=utf-8").to_string(), r["body"].as_str().unwrap_or("").as_bytes().to_vec());
        if session.is_object() && route.is_none_or(|r| r["needs_session"] == true) && !holds {
            return pick(&session["logged_out"]);
        }
        route.map_or((404, "text/plain".into(), b"no route".to_vec()), pick)
    }
}

/// Serve `site` on a loopback port: HTTP/1.1 with keep-alive, bodies by `Content-Length`.
async fn serve(site: Arc<Site>) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let site = Arc::clone(&site);
            tokio::spawn(async move {
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let mut lines = head.split("\r\n");
                        let first: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
                        let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
                        let length: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
                        if buf.len() < end + 4 + length {
                            break;
                        }
                        let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).into_owned();
                        buf.drain(..end + 4 + length);
                        let (method, target) = (first.first().copied().unwrap_or("").to_string(), first.get(1).copied().unwrap_or("").to_string());
                        let (status, ct, data) = site.answer(&method, &target, &headers);
                        site.asked.lock().unwrap().push(Asked { method, uri: target, headers, body, status });
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-type: {ct}\r\ncontent-length: {}\r\n\r\n", data.len()).into_bytes();
                        out.extend_from_slice(&data);
                        if s.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                    match s.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
            });
        }
    });
    addr
}

fn golden_dir() -> std::path::PathBuf {
    rig::root().join(format!("verify/golden/prowlarr-{}/native", rig::pin("PROWLARR_VERSION")))
}

fn golden(t: &Tracker) -> Value {
    serde_json::from_str(&std::fs::read_to_string(golden_dir().join(format!("{}.json", t.name))).expect("golden")).expect("JSON")
}

/// The site's search requests of a step that count: not logins, not those Prowlarr sent with a
/// bare `Bearer` that the site turned away.
fn searches<'a>(upstream: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>, u16)>, login: &str) -> Vec<String> {
    upstream.filter(|(method, uri, auth, status)| !(*method == "POST" && uri.trim_start_matches('/') == login) && !(matches!(status, 401 | 412) && auth.is_some_and(|a| a.trim() == "Bearer"))).map(|(m, u, _, _)| format!("{m} {u}")).collect()
}

/// The text form of a group's settings.
fn settings(g: &Group) -> Vec<(String, String)> {
    g.settings.iter().map(|(k, v)| ((*k).to_string(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect()
}

/// One group through dredgr: the differences from Prowlarr's recording.
async fn replay_group(t: &Tracker, table: &Group, rec: &Value, login_path: &str) -> Vec<String> {
    use dredgr_server::api::{self, State};
    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::Indexer;
    use http_body_util::BodyExt as _;

    let site = Arc::new(Site::default());
    let addr = serve(Arc::clone(&site)).await;
    let base = format!("http://{addr}/");
    let theirs_base = rec["base"].as_str().expect("base").to_string();
    let id = rec["steps"].as_array().expect("steps").iter().find_map(|s| s["indexer_id"].as_u64()).unwrap_or(1) as u32;
    let name = format!("{}-{}", t.name, table.name);
    let cfg = IndexerConfig { id, name, definition: None, torznab: None, newznab: None, native: Some(t.name.into()), base_url: base.clone(), settings: settings(table), request_timeout_s: None, tags: Vec::new(), sync_profile: 1, options: Default::default(), source: Default::default() };
    let limits = dredgr_server::transport::Limits { spacing: Duration::from_millis(5), tracker_spacing: false, ..Default::default() };
    let berlin = dredgr_server::tz::LocalZone::from_tzif("Europe/Berlin", &std::fs::read("/usr/share/zoneinfo/Europe/Berlin").expect("Europe/Berlin zone file")).expect("zone");
    let state = Arc::new(State {
        api_key: "k".into(),
        url_base: String::new(),
        deadline: Duration::from_secs(20).into(),
        config: dredgr_server::store::Current::new(dredgr_server::api::Snapshot { indexers: std::collections::HashMap::from([(id, Arc::new(Indexer::with_limits(cfg, limits)))]) }),
        hosts: Default::default(),
        zone: berlin,
        links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
        system: Default::default(),
    });
    let ask = |uri: String| {
        let state = Arc::clone(&state);
        async move {
            let req = hyper::Request::builder().uri(&uri).header("host", "localhost:9696").body(http_body_util::Empty::<hyper::body::Bytes>::new()).expect("request");
            let answer = api::handle(state, req).await;
            let status = answer.status().as_u16();
            let retry_after = answer.headers().contains_key("retry-after");
            (status, retry_after, answer.into_body().collect().await.expect("body").to_bytes().to_vec())
        }
    };
    let clock = dredgr_engine::date::Clock { now: dredgr_engine::date::Timestamp(0), zone: &crate::compare::CentralEurope };
    let mut diffs = Vec::new();
    let mut last_feed = String::new();
    let mut last_query: Option<String> = None;
    let (mut their_logins, mut our_logins) = (0usize, 0usize);
    let steps = rec["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), table.steps.len(), "{}: the golden is of another table", table.name);
    for (step, s) in table.steps.iter().zip(steps) {
        let upstream = s["upstream"].as_array().cloned().unwrap_or_default();
        their_logins += upstream.iter().filter(|u| u["method"] == "POST" && u["uri"].as_str().is_some_and(|x| x.trim_start_matches('/') == login_path)).count();
        site.asked.lock().unwrap().clear();
        let label = format!("{}/{} {}{}", t.name, table.name, s["step"].as_str().unwrap_or(""), s["case"].as_str().map(|c| format!(":{c}")).unwrap_or_default());
        match step {
            Step::Site { site: model } => {
                *site.model.lock().unwrap() = serde_json::from_str(&model.to_string().replace("{BASE}", &base)).expect("site JSON");
                continue;
            }
            // NT-a2b: the add and the test action through the native API. A saved add leaves a
            // token behind: had here by a search on the add's site, not compared.
            Step::Add { .. } | Step::Retry if s["status"] == 201 => {
                let _ = ask(format!("/{id}/api?t=search&q=&extended=1&apikey=k")).await;
                our_logins = 0;
                continue;
            }
            Step::Add { .. } | Step::Retry | Step::Test => continue,
            Step::Search { case, .. } => {
                let query = s["query"].as_str().expect("query").replace("{APIKEY}", "k");
                // Prowlarr's searches were 6.1 s apart: one identical to the last would share its
                // result here (D-022) unless it waits out the spacing too.
                if last_query.as_deref() == Some(query.as_str()) {
                    tokio::time::sleep(dredgr_server::transport::HOST_SPACING + Duration::from_millis(100)).await;
                }
                last_query = Some(query.clone());
                let (status, retry_after, body) = ask(query).await;
                let body = String::from_utf8(body).expect("UTF-8").replace(&base, &theirs_base);
                if let Some((_, _, why)) = DIFFERENT.iter().find(|(g, c, _)| *g == table.name && c == case) {
                    assert_eq!(s["status"], 400, "{label}: declared ({why}) but Prowlarr answered {}", s["status"]);
                    continue;
                }
                if u64::from(status) != s["status"].as_u64().expect("status") {
                    diffs.push(format!("{label}: status: prowlarr {} | dredgr {status}: {}", s["status"], body.chars().take(200).collect::<String>()));
                    continue;
                }
                let theirs_retry = s["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "retry-after"));
                if retry_after != theirs_retry {
                    diffs.push(format!("{label}: Retry-After: prowlarr {theirs_retry} | dredgr {retry_after}"));
                }
                if status == 200 {
                    let theirs: Vec<Item> = s["items"].as_array().expect("items").iter().map(|i| i.as_object().expect("item").iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).collect();
                    let ours = feed_items(&body);
                    if theirs.len() != ours.len() {
                        diffs.push(format!("{label}: items: prowlarr {} | dredgr {}", theirs.len(), ours.len()));
                    }
                    for (n, (p, d)) in theirs.iter().zip(&ours).enumerate() {
                        for (k, what) in diff_items(p, d, &clock, 0) {
                            diffs.push(format!("{label}: item {n} ({}): {k}: {what}", p.get("title").map_or("", String::as_str)));
                        }
                    }
                    last_feed = body;
                }
            }
            Step::Caps => {
                let (status, _, body) = ask(format!("/{id}/api?t=caps&apikey=k")).await;
                let ours = String::from_utf8(body).expect("UTF-8").replace(&format!("<server title=\"{}\" />", dredgr_server::torznab::SERVER_TITLE), "<server title=\"Prowlarr\" />");
                if u64::from(status) != s["status"].as_u64().expect("status") {
                    diffs.push(format!("{label}: status: prowlarr {} | dredgr {status}", s["status"]));
                } else if let Err(first) = crate::corpus::caps_compare(s["body"].as_str().expect("caps body"), &ours) {
                    diffs.push(format!("{label}: {first}"));
                }
            }
            Step::Grab { item } => {
                let links = super::links(&last_feed);
                let link = links.get(*item).unwrap_or_else(|| panic!("{label}: no item {item} in dredgr's last feed"));
                let path = link.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, p)| format!("/{p}")).expect("a link with a path");
                let (status, _, body) = ask(path).await;
                if u64::from(status) != s["status"].as_u64().expect("status") {
                    diffs.push(format!("{label}: status: prowlarr {} | dredgr {status}", s["status"]));
                } else if status == 200 {
                    let theirs = std::fs::read(golden_dir().join(s["body_file"].as_str().expect("body_file"))).expect("grabbed file");
                    if theirs != body {
                        diffs.push(format!("{label}: the file differs ({} against {} bytes)", theirs.len(), body.len()));
                    }
                }
            }
        }
        let asked = site.asked.lock().unwrap().clone();
        our_logins += asked.iter().filter(|a| a.method == "POST" && a.uri.trim_start_matches('/') == login_path).count();
        let theirs = searches(upstream.iter().map(|u| (u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0] == "authorization")).and_then(|kv| kv[1].as_str()), u["status"].as_u64().unwrap_or(0) as u16)), login_path);
        let ours = searches(asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.headers.iter().find(|(k, _)| k == "authorization").map(|(_, v)| v.as_str()), a.status)), login_path);
        if theirs != ours {
            diffs.push(format!("{label}: the site's requests:\n    prowlarr {theirs:?}\n    dredgr   {ours:?}"));
        }
        // Every login dredgr sent is Prowlarr's form.
        for a in asked.iter().filter(|a| a.method == "POST") {
            let want = upstream.iter().chain(steps.iter().flat_map(|s| s["upstream"].as_array().into_iter().flatten())).find(|u| u["method"] == "POST").map(|u| (u["body"].as_str().unwrap_or(""), u["headers"].clone()));
            if let Some((body, _)) = want
                && body != a.body
            {
                diffs.push(format!("{label}: the login's form: prowlarr {body:?} | dredgr {:?}", a.body));
            }
            if a.headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()) != Some("application/json") {
                diffs.push(format!("{label}: the login does not ask for JSON"));
            }
        }
        // A download sends no token (as Prowlarr's).
        for a in asked.iter().filter(|a| !a.uri.contains("/api/")) {
            if a.headers.iter().any(|(k, _)| k == "authorization") {
                diffs.push(format!("{label}: a download carries the token"));
            }
        }
    }
    if our_logins > their_logins {
        diffs.push(format!("{}/{}: dredgr logged in {our_logins} times, Prowlarr {their_logins}", t.name, table.name));
    }
    diffs
}

/// Every group of every tracker with a golden through dredgr's server: no difference beyond
/// the declared ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_group_answers_as_prowlarr() {
    let mut diffs = Vec::new();
    let mut groups = 0;
    for t in super::TRACKERS {
        let doc = golden(t);
        assert_eq!(doc["digest"], super::digest(t).as_str(), "{}: the golden is of another model: `cargo xt compare native {}`", t.name, t.name);
        let login_path = match t.name {
            "avistaz" => "api/v1/jackett/auth",
            other => panic!("{other}: its login path"),
        };
        let table = (t.groups)();
        let recs = doc["groups"].as_array().expect("groups");
        // One group after another: each is its own site and indexer and takes milliseconds.
        for g in &table {
            let rec = recs.iter().find(|r| r["name"] == g.name).unwrap_or_else(|| panic!("{}: no group {} in the golden", t.name, g.name));
            diffs.extend(replay_group(t, g, rec, login_path).await);
        }
        groups += table.len();
    }
    assert!(groups >= 38, "{groups}");
    assert!(diffs.is_empty(), "{} differences from Prowlarr:\n{}", diffs.len(), diffs.join("\n"));
}
