//! The download-block recordings (`verify/golden/<prowlarr>/login/dl-*.json`)
//! replayed through dredgr's server, in process: a local site answers every request with
//! the answer the mock gave Prowlarr's same request in the same step; the search goes through the
//! Torznab feed and the grab through the feed's own link, as an app sends them. Per grab: what the
//! app gets (the file, the magnet link it is sent to, or a failure) is what Prowlarr's app got,
//! and dredgr's site requests are Prowlarr's in Prowlarr's order with repeats left out
//! (`verify/EXPLAINED.toml` `download-block-requests`), so a POST asked again after a 5xx, or a
//! request Prowlarr never sent, is a difference. A failure's status is Prowlarr's, but 404 for a
//! release gone at the site (EXPLAINED `grab-gone-404`).

use std::sync::{Arc, Mutex};

use dredgr_server::api::{self, Snapshot, State};
use dredgr_server::config::IndexerConfig;
use dredgr_server::indexer::Indexer;
use http_body_util::BodyExt as _;
use serde_json::{Value, json};

use crate::compare::golden_body_bytes;
use crate::compare_options::replay::limits;
use crate::rig;

/// The local site: the current step's recorded requests with their answers, which of them
/// dredgr's requests took, and what dredgr asked.
#[derive(Default)]
struct Site {
    recorded: Mutex<Vec<Value>>,
    taken: Mutex<Vec<bool>>,
    asked: Mutex<Vec<(String, String)>>,
    /// Every request of the step with its body, and whether the kept session answered it.
    sent: Mutex<Vec<(String, String, String, bool)>>,
    /// The site's session cookie and the answers it gave with it, from any step (the captcha
    /// replay only): a request carrying it that the step's recording sends to the login (Prowlarr
    /// had dropped its session, dredgr kept it) gets that answer instead.
    kept: Option<(String, Vec<Value>)>,
}

impl Site {
    fn step(&self, upstream: &[Value]) {
        *self.recorded.lock().unwrap() = upstream.to_vec();
        *self.taken.lock().unwrap() = vec![false; upstream.len()];
        self.asked.lock().unwrap().clear();
        self.sent.lock().unwrap().clear();
    }

    /// [`Site::answer`], or the kept session's answer (see `kept`).
    fn answer_with(&self, method: &str, uri: &str, cookie: &str, body: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut answer = self.answer(method, uri);
        let mut by_session = false;
        if let Some((sid, answers)) = &self.kept
            && cookie.split("; ").any(|c| c == sid)
            && (answer.0 == 404 || (300..400).contains(&answer.0))
            && let Some(p) = answers.iter().find(|p| {
                p["method"] == method && p["uri"].as_str().and_then(|u| u.split('?').next()) == uri.split('?').next()
            })
        {
            let headers = p["resp_headers"]
                .as_array()
                .map(|h| {
                    h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect()
                })
                .unwrap_or_default();
            answer = (p["status"].as_u64().unwrap_or(500) as u16, headers, golden_body_bytes(&p["resp_body"]));
            by_session = true;
        }
        self.sent.lock().unwrap().push((method.to_string(), uri.to_string(), body.to_string(), by_session));
        answer
    }

    /// The recorded answer to the first request of this method and URI not yet taken (else the
    /// last one taken: a request Prowlarr sent fewer times); 404 when Prowlarr never sent it.
    fn answer(&self, method: &str, uri: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        // Prowlarr appends `before`'s query to a path holding a `?` with no `&`
        // (`dl-beforeget-abs`; EXPLAINED `download-before-query`): the one rewrite allowed.
        let uri = uri.replacen("/thanks&", "/thanks", 1);
        let uri = uri.as_str();
        self.asked.lock().unwrap().push((method.to_string(), uri.to_string()));
        let recorded = self.recorded.lock().unwrap();
        let mut taken = self.taken.lock().unwrap();
        let same = |p: &Value| p["method"] == method && p["uri"] == uri;
        let i = recorded
            .iter()
            .enumerate()
            .position(|(i, p)| !taken[i] && same(p))
            .or_else(|| recorded.iter().rposition(same));
        let Some(i) = i else { return (404, Vec::new(), Vec::new()) };
        taken[i] = true;
        let p = &recorded[i];
        let headers = p["resp_headers"]
            .as_array()
            .map(|h| {
                h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect()
            })
            .unwrap_or_default();
        (p["status"].as_u64().unwrap_or(500) as u16, headers, golden_body_bytes(&p["resp_body"]))
    }
}

async fn serve(site: Arc<Site>) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.expect("accept");
            let site = Arc::clone(&site);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_string();
                        let length: usize = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() < end + 4 + length {
                            break;
                        }
                        let sent = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).to_string();
                        buf.drain(..end + 4 + length);
                        let cookie = head
                            .lines()
                            .find_map(|l| {
                                l.get(..7)
                                    .filter(|h| h.eq_ignore_ascii_case("cookie:"))
                                    .map(|_| l[7..].trim().to_string())
                            })
                            .unwrap_or_default();
                        let mut first = head.split(' ');
                        let (method, uri) =
                            (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                        let (status, headers, body) = site.answer_with(&method, &uri, &cookie, &sent);
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
                        for (k, v) in headers.iter().filter(|(k, _)| {
                            !k.eq_ignore_ascii_case("content-length")
                                && !k.eq_ignore_ascii_case("transfer-encoding")
                                && !k.eq_ignore_ascii_case("content-encoding")
                        }) {
                            out.push_str(&format!("{k}: {v}\r\n"));
                        }
                        out.push_str("\r\n");
                        let mut bytes = out.into_bytes();
                        bytes.extend_from_slice(&body);
                        if s.write_all(&bytes).await.is_err() {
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

struct Got {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

async fn ask(state: &Arc<State>, uri: &str) -> Got {
    let req = hyper::Request::builder()
        .uri(uri)
        .header("host", "localhost:9696")
        .body(http_body_util::Empty::<hyper::body::Bytes>::new())
        .expect("request");
    let answer = api::handle(Arc::clone(state), req).await;
    let location = answer.headers().get(hyper::header::LOCATION).and_then(|v| v.to_str().ok()).map(str::to_string);
    let status = answer.status().as_u16();
    let body = answer.into_body().collect().await.expect("body").to_bytes().to_vec();
    Got { status, location, body }
}

/// Whether `ours` is `theirs` with some left out, in order.
fn subsequence(ours: &[(String, String)], theirs: &[(String, String)]) -> bool {
    let mut it = theirs.iter();
    ours.iter().all(|o| it.any(|t| t == o))
}

/// dredgr's server with the recording's indexer (id 1) on the local site at `addr`.
fn state_for(g: &Value, addr: std::net::SocketAddr) -> Arc<State> {
    let name = g["scenario"].as_str().expect("scenario");
    let path = g["url"].as_str().expect("url").splitn(4, '/').nth(3).expect("a path");
    let def = rig::root().join(format!("rig/defs/{}.yml", g["definition"].as_str().expect("definition")));
    let settings = g["settings"]
        .as_array()
        .expect("settings")
        .iter()
        .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
        .collect();
    let cfg = IndexerConfig {
        id: 1,
        name: name.into(),
        definition: Some(def),
        torznab: None,
        native: None,
        newznab: None,
        base_url: format!("http://{addr}/{path}"),
        settings,
        request_timeout_s: None,
        tags: Vec::new(),
        sync_profile: 1,
        options: Default::default(),
        source: Default::default(),
    };
    Arc::new(State {
        api_key: "k".into(),
        url_base: String::new(),
        deadline: std::time::Duration::from_secs(20).into(),
        config: dredgr_server::store::Current::new(Snapshot {
            indexers: [(1, Arc::new(Indexer::with_limits(cfg, limits())))].into_iter().collect(),
        }),
        hosts: Default::default(),
        zone: dredgr_server::tz::LocalZone::utc(),
        links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
        system: Default::default(),
    })
}

/// A call to dredgr's own API (`/dredgr/v1<path>`) with its key: the status and the JSON answer.
async fn call(state: &Arc<State>, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let req = hyper::Request::builder()
        .method(method)
        .uri(format!("/dredgr/v1{path}"))
        .header("host", "localhost:9696")
        .header("x-api-key", "k");
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(http_body_util::Full::new(hyper::body::Bytes::from(b.to_string()))),
        None => req.body(http_body_util::Full::new(hyper::body::Bytes::new())),
    };
    let answer = api::handle(Arc::clone(state), req.expect("request")).await;
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.expect("body").to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// The captcha recordings (`cap-*`) through dredgr's API in process, as a
/// user of dredgr does what the recorded user did in Prowlarr: Prowlarr's `checkCaptcha` is
/// `POST /indexers/{id}/captcha`; its add (a test) is the answer route when an answer was
/// typed and a captcha waits (`GET .../captcha` gives its id), else `POST .../test`; its test
/// and searches are dredgr's. Per step: the captcha offered (type and image), the site's requests
/// (method, URI, body) in Prowlarr's order, and the outcome (works, stopped at a captcha, the
/// site's refusal quoted). An answer with no captcha waiting is refused unsent (409), the add
/// then a test. Where dredgr kept the session of its login and Prowlarr had dropped it
/// (EXPLAINED `captcha-session-kept`), dredgr's step is one request, the step's own, answered by
/// the site's session, and works; Prowlarr's logs in again, and fails where the page shows the
/// captcha again (`cap-ok`, `cap-test`).
async fn replay_captcha(g: &Value) -> Vec<String> {
    let name = g["scenario"].as_str().expect("scenario");
    let steps = g["steps"].as_array().expect("steps");
    let sid = g["site"]["session"]["cookie"].as_str().expect("the site's session cookie").to_string();
    let with_session = steps
        .iter()
        .flat_map(|s| s["upstream"].as_array().cloned().unwrap_or_default())
        .filter(|p| {
            p["status"] == 200
                && p["headers"].as_array().is_some_and(|h| {
                    h.iter()
                        .any(|kv| kv[0] == "cookie" && kv[1].as_str().is_some_and(|c| c.split("; ").any(|c| c == sid)))
                })
        })
        .collect();
    let site = Arc::new(Site { kept: Some((sid, with_session)), ..Site::default() });
    let addr = serve(Arc::clone(&site)).await;
    let state = state_for(g, addr);
    let mut diffs = Vec::new();
    let mut typed: Option<String> = None;
    for (n, step) in steps.iter().enumerate() {
        let what = step["step"].as_str().unwrap_or("");
        let label = format!("{name} step {n} ({what})");
        let upstream = step["upstream"].as_array().cloned().unwrap_or_default();
        let answer = &step["answer"];
        let theirs: Vec<(String, String, String)> = upstream
            .iter()
            .map(|p| {
                (
                    p["method"].as_str().unwrap_or("").into(),
                    p["uri"].as_str().unwrap_or("").into(),
                    p["body"].as_str().unwrap_or("").into(),
                )
            })
            .collect();
        site.step(&upstream);
        if let Some(text) = what.strip_prefix("answer ") {
            typed = Some(serde_json::from_str(text).expect("answer text"));
            continue;
        }
        let (prowlarr_ok, ours_ok, test) = match what {
            "captcha" => {
                let (status, got) = call(&state, "POST", "/indexers/1/captcha", None).await;
                let theirs_image = &answer["body"]["captchaRequest"];
                let ours_image = if got["captcha"].is_null() {
                    Value::Null
                } else {
                    json!({ "type": "image", "contentType": got["captcha"]["contentType"], "imageData": got["captcha"]["imageData"] })
                };
                if status != 200 || ours_image != *theirs_image {
                    diffs.push(format!("{label}: captcha: prowlarr {theirs_image} | dredgr {status} {got}"));
                }
                (true, status == 200, None)
            }
            "add" | "test" => {
                let mut test = None;
                if let Some(text) = typed.take() {
                    let id = call(&state, "GET", "/indexers/1/captcha", None).await.1["captcha"]["id"].clone();
                    let (status, got) = call(
                        &state,
                        "POST",
                        "/indexers/1/captcha/answer",
                        Some(json!({ "captchaId": id.as_str().unwrap_or("none"), "answer": text })),
                    )
                    .await;
                    match (id.is_null(), status) {
                        (false, 200) => test = Some(got),
                        (true, 409) if site.sent.lock().unwrap().is_empty() => {}
                        _ => diffs
                            .push(format!("{label}: the answer (captcha waiting: {}): {status} {got}", !id.is_null())),
                    }
                }
                let test = match test {
                    Some(t) => t,
                    None => {
                        let (status, got) = call(&state, "POST", "/indexers/1/test", None).await;
                        if status != 200 {
                            diffs.push(format!("{label}: the test answered {status} {got}"));
                        }
                        got
                    }
                };
                let theirs_ok = answer["status"] == if what == "add" { 201 } else { 200 };
                (theirs_ok, test["ok"] == true, Some(test))
            }
            w if w.starts_with("search ") => {
                let q: String = serde_json::from_str(&w["search ".len()..]).expect("query");
                let got = ask(&state, &format!("/1/api?t=search&apikey=k&q={}", q.replace(' ', "%20"))).await;
                let items = String::from_utf8_lossy(&got.body).matches("<item>").count();
                (answer["status"] == 200, got.status == 200 && items > 0, None)
            }
            _ => continue,
        };
        let sent = site.sent.lock().unwrap().clone();
        let ours: Vec<(String, String, String)> =
            sent.iter().map(|(m, u, b, _)| (m.clone(), u.clone(), b.clone())).collect();
        if sent.iter().any(|s| s.3) {
            // Prowlarr logged in again there (and met the captcha unless the page showed none);
            // EXPLAINED `captcha-session-kept`.
            if ours.len() != 1
                || theirs.len() < 2
                || theirs.first().map(|t| (&t.0, &t.1)) != Some((&ours[0].0, &ours[0].1))
                || !ours_ok
            {
                diffs.push(format!("{label}: with the session kept: prowlarr {theirs:?} (works: {prowlarr_ok}) | dredgr {ours:?} (works: {ours_ok})"));
            }
            continue;
        }
        if ours != theirs {
            diffs.push(format!("{label}: requests: prowlarr {theirs:?} | dredgr {ours:?}"));
        }
        if prowlarr_ok != ours_ok {
            diffs.push(format!(
                "{label}: works: prowlarr {prowlarr_ok} {} | dredgr {ours_ok} {}",
                answer.to_string().chars().take(300).collect::<String>(),
                test.as_ref().map(Value::to_string).unwrap_or_default()
            ));
        }
        if let Some(test) = &test {
            let reason = test["reason"].as_str().unwrap_or("");
            // Stopped at a captcha: Prowlarr's "Found captcha during automatic login"; dredgr's
            // reason says so and offers the image.
            let their_captcha =
                answer["body"].as_str().is_some_and(|b| b.contains("Found captcha during automatic login"));
            let our_captcha = reason.contains("captcha") && test["captcha"]["imageData"].is_string();
            if their_captcha != our_captcha {
                diffs.push(format!(
                    "{label}: stopped at a captcha: prowlarr {their_captcha}, dredgr {our_captcha} ({test})"
                ));
            }
            if let Some(message) = crate::login::prowlarr_login_message(answer).filter(|m| !m.contains("captcha"))
                && !reason.contains(&message)
            {
                diffs.push(format!("{label}: the site's refusal: prowlarr {message:?} | dredgr {reason:?}"));
            }
        }
    }
    diffs
}

/// One recording through the server; its differences.
async fn replay(g: &Value) -> Vec<String> {
    let name = g["scenario"].as_str().expect("scenario");
    let site = Arc::new(Site::default());
    let addr = serve(Arc::clone(&site)).await;
    let state = state_for(g, addr);
    let mut diffs = Vec::new();
    let mut link: Option<String> = None;
    for (n, step) in g["steps"].as_array().expect("steps").iter().enumerate() {
        let what = step["step"].as_str().unwrap_or("");
        let label = format!("{name} step {n} ({what})");
        let upstream = step["upstream"].as_array().cloned().unwrap_or_default();
        let answer = &step["answer"];
        let theirs: Vec<(String, String)> = upstream
            .iter()
            .map(|p| (p["method"].as_str().unwrap_or("").to_string(), p["uri"].as_str().unwrap_or("").to_string()))
            .collect();
        site.step(&upstream);
        if let Some(q) = what.strip_prefix("search ") {
            let q: String = serde_json::from_str(q).expect("query");
            let mut uri = "/1/api?t=search&apikey=k".to_string();
            if !q.is_empty() {
                uri.push_str(&format!("&q={}", q.replace(' ', "%20")));
            }
            let got = ask(&state, &uri).await;
            let body = String::from_utf8_lossy(&got.body).to_string();
            let links: Vec<String> = body
                .split("<enclosure url=\"")
                .skip(1)
                .filter_map(|s| s.split('"').next())
                .map(|l| l.replace("&amp;", "&"))
                .collect();
            if answer["status"] == 200 && got.status == 200 && answer["items"].as_u64() != Some(links.len() as u64) {
                diffs.push(format!("{label}: Prowlarr {} items, dredgr {}", answer["items"], links.len()));
            }
            link = links.into_iter().next();
            continue;
        }
        if what != "grab" {
            continue;
        }
        let Some(l) = &link else {
            diffs.push(format!("{label}: no link from dredgr's last search"));
            continue;
        };
        let got = ask(&state, l.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
        let asked = site.asked.lock().unwrap().clone();
        let relogin = asked.iter().any(|(_, u)| u.ends_with("takelogin.php"));
        let their_magnet = answer["location"].as_str().filter(|l| l.starts_with("magnet:"));
        let ours = if got.status == 200 && got.body.starts_with(b"d8:announce") {
            format!("a file of {} bytes", got.body.len())
        } else if got.status == 301 {
            format!("sent to {:?}", got.location)
        } else {
            format!(
                "a failure ({} {})",
                got.status,
                String::from_utf8_lossy(&got.body).chars().take(160).collect::<String>()
            )
        };
        let theirs_outcome = if answer["torrent"] == true {
            format!("a file of {} bytes", answer["bytes"])
        } else if let Some(m) = their_magnet {
            format!("sent to {:?}", Some(m))
        } else {
            "a failure".to_string()
        };
        // A failure's status by this rule: Prowlarr's, but 404 where the link answered
        // 404 or 410 (Prowlarr: 410, or 500 for the site's 410; EXPLAINED `grab-gone-404`). A
        // block's page answering 404 is no link found (`dl-sel-404`): 500 in both. After a
        // failure that backed off, Prowlarr's 429 is due here too.
        let theirs_status = answer["status"].as_u64().unwrap_or(0);
        let last = upstream.last().and_then(|p| p["status"].as_u64());
        let due = if theirs_status == 410 || (theirs_status == 500 && last == Some(410)) { 404 } else { theirs_status };
        let same = ours == theirs_outcome
            || (theirs_outcome == "a failure" && ours.starts_with("a failure") && u64::from(got.status) == due);
        if !same {
            diffs.push(format!("{label}: prowlarr {theirs_outcome} | dredgr {ours}"));
        }
        // dredgr's own login when the site turned the block away (EXPLAINED
        // `download-block-relogin`) has no recording to follow.
        if !relogin && !subsequence(&asked, &theirs) {
            diffs.push(format!("{label}: requests: prowlarr {theirs:?} | dredgr {asked:?}"));
        }
    }
    diffs
}

#[tokio::test]
async fn download_blocks_through_the_server_as_prowlarr() {
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/login"));
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("goldens")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("dl-")))
        .collect();
    names.sort();
    assert!(names.len() >= 34, "{} download-block recordings", names.len());
    let mut all = Vec::new();
    for path in &names {
        let g: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json");
        all.extend(replay(&g).await);
    }
    assert!(all.is_empty(), "{} difference(s) in {} recordings:\n{}", all.len(), names.len(), all.join("\n"));
}

#[tokio::test]
async fn captchas_through_the_api_as_prowlarr() {
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/login"));
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("goldens")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("cap-")))
        .collect();
    names.sort();
    assert_eq!(names.len(), 11, "captcha recordings");
    let mut all = Vec::new();
    for path in &names {
        let g: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json");
        all.extend(replay_captcha(&g).await);
    }
    assert!(all.is_empty(), "{} difference(s) in {} recordings:\n{}", all.len(), names.len(), all.join("\n"));
}
