//! The download-block recordings (`verify/golden/<prowlarr>/login/dl-*.json`, D-201, D-202)
//! replayed through dredgr's server, in process (DL-b): a local site answers every request with
//! the answer the mock gave Prowlarr's same request in the same step; the search goes through the
//! Torznab feed and the grab through the feed's own link, as an app sends them. Per grab: what the
//! app gets (the file, the magnet link it is sent to, or a failure) is what Prowlarr's app got,
//! and dredgr's site requests are Prowlarr's in Prowlarr's order with repeats left out
//! (`verify/EXPLAINED.toml` `download-block-requests`), so a POST asked again after a 5xx, or a
//! request Prowlarr never sent, is a difference. A failure's status is Prowlarr's, but 404 for a
//! release gone at the site (D-205 (4), EXPLAINED `grab-gone-404`).

use std::sync::{Arc, Mutex};

use dredgr_server::api::{self, Snapshot, State};
use dredgr_server::config::IndexerConfig;
use dredgr_server::indexer::Indexer;
use http_body_util::BodyExt as _;
use serde_json::Value;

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
}

impl Site {
    fn step(&self, upstream: &[Value]) {
        *self.recorded.lock().unwrap() = upstream.to_vec();
        *self.taken.lock().unwrap() = vec![false; upstream.len()];
        self.asked.lock().unwrap().clear();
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
        let i = recorded.iter().enumerate().position(|(i, p)| !taken[i] && same(p)).or_else(|| recorded.iter().rposition(same));
        let Some(i) = i else { return (404, Vec::new(), Vec::new()) };
        taken[i] = true;
        let p = &recorded[i];
        let headers = p["resp_headers"].as_array().map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect()).unwrap_or_default();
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
                        let length: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                        if buf.len() < end + 4 + length {
                            break;
                        }
                        buf.drain(..end + 4 + length);
                        let mut first = head.split(' ');
                        let (method, uri) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                        let (status, headers, body) = site.answer(&method, &uri);
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
                        for (k, v) in headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-length") && !k.eq_ignore_ascii_case("transfer-encoding") && !k.eq_ignore_ascii_case("content-encoding")) {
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
    let req = hyper::Request::builder().uri(uri).header("host", "localhost:9696").body(http_body_util::Empty::<hyper::body::Bytes>::new()).expect("request");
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

/// One recording through the server; its differences.
async fn replay(g: &Value) -> Vec<String> {
    let name = g["scenario"].as_str().expect("scenario");
    let site = Arc::new(Site::default());
    let addr = serve(Arc::clone(&site)).await;
    let path = g["url"].as_str().expect("url").splitn(4, '/').nth(3).expect("a path");
    let def = rig::root().join(format!("rig/defs/{}.yml", g["definition"].as_str().expect("definition")));
    let settings = g["settings"].as_array().expect("settings").iter().map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string())).collect();
    let cfg = IndexerConfig { id: 1, name: name.into(), definition: Some(def), torznab: None, native: None, newznab: None, base_url: format!("http://{addr}/{path}"), settings, request_timeout_s: None, tags: Vec::new(), sync_profile: 1, options: Default::default(), source: Default::default() };
    let state = Arc::new(State {
        api_key: "k".into(),
        url_base: String::new(),
        deadline: std::time::Duration::from_secs(20).into(),
        config: dredgr_server::store::Current::new(Snapshot { indexers: [(1, Arc::new(Indexer::with_limits(cfg, limits())))].into_iter().collect() }),
        hosts: Default::default(),
        zone: dredgr_server::tz::LocalZone::utc(),
        links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
        system: Default::default(),
    });
    let mut diffs = Vec::new();
    let mut link: Option<String> = None;
    for (n, step) in g["steps"].as_array().expect("steps").iter().enumerate() {
        let what = step["step"].as_str().unwrap_or("");
        let label = format!("{name} step {n} ({what})");
        let upstream = step["upstream"].as_array().cloned().unwrap_or_default();
        let answer = &step["answer"];
        let theirs: Vec<(String, String)> = upstream.iter().map(|p| (p["method"].as_str().unwrap_or("").to_string(), p["uri"].as_str().unwrap_or("").to_string())).collect();
        site.step(&upstream);
        if let Some(q) = what.strip_prefix("search ") {
            let q: String = serde_json::from_str(q).expect("query");
            let mut uri = "/1/api?t=search&apikey=k".to_string();
            if !q.is_empty() {
                uri.push_str(&format!("&q={}", q.replace(' ', "%20")));
            }
            let got = ask(&state, &uri).await;
            let body = String::from_utf8_lossy(&got.body).to_string();
            let links: Vec<String> = body.split("<enclosure url=\"").skip(1).filter_map(|s| s.split('"').next()).map(|l| l.replace("&amp;", "&")).collect();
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
            format!("a failure ({} {})", got.status, String::from_utf8_lossy(&got.body).chars().take(160).collect::<String>())
        };
        let theirs_outcome = if answer["torrent"] == true {
            format!("a file of {} bytes", answer["bytes"])
        } else if let Some(m) = their_magnet {
            format!("sent to {:?}", Some(m))
        } else {
            "a failure".to_string()
        };
        // A failure's status by D-205 (4)'s rule: Prowlarr's, but 404 where the link answered
        // 404 or 410 (Prowlarr: 410, or 500 for the site's 410; EXPLAINED `grab-gone-404`). A
        // block's page answering 404 is no link found (`dl-sel-404`): 500 in both. After a
        // failure that backed off, Prowlarr's 429 is due here too.
        let theirs_status = answer["status"].as_u64().unwrap_or(0);
        let last = upstream.last().and_then(|p| p["status"].as_u64());
        let due = if theirs_status == 410 || (theirs_status == 500 && last == Some(410)) { 404 } else { theirs_status };
        let same = ours == theirs_outcome || (theirs_outcome == "a failure" && ours.starts_with("a failure") && u64::from(got.status) == due);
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
    let mut names: Vec<_> = std::fs::read_dir(&dir).expect("goldens").map(|e| e.expect("entry").path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("dl-"))).collect();
    names.sort();
    assert!(names.len() >= 34, "{} download-block recordings", names.len());
    let mut all = Vec::new();
    for path in &names {
        let g: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json");
        all.extend(replay(&g).await);
    }
    assert!(all.is_empty(), "{} difference(s) in {} recordings:\n{}", all.len(), names.len(), all.join("\n"));
}
