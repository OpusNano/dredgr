//! `cargo xt compare api`: the pinned Prowlarr's REST API, recorded as
//! golden data for dredgr's Prowlarr-shaped routes: `/ping`, `/api`, `/api/v1/system/status`,
//! `/api/v1/health`, `/api/v1/indexer`, `/api/v1/indexerstatus`, `/api/v1/indexerstats`,
//! `/api/v1/search` (GET, and POST's refusal without a download client), `/api/v1/indexer/testall`,
//! `/api/v1/appprofile` (the default, one added that the disabled site is put on, one by id);
//! with the key in the header, in the query and missing. The clients this serves: Homepage
//! (`indexerstats` with `?apikey=`), Homarr (`indexer`, `indexerstatus`, `system/status`, `/api`,
//! `testall`, `X-Api-Key`), mobile apps (search). Three Generic Torznab sites of the mock: one
//! that works (its first torrent grabs, its second answers 404), one whose searches fail (500),
//! one disabled and tagged. Each route is asked before and after searches and grabs, so status,
//! stats and health have something to show.
//!
//! Written to `verify/golden/<prowlarr>/api/api.json`: each step's request and Prowlarr's answer
//! (status, content type, body; the API key, data folder and checkout path replaced by
//! placeholders). Loopback only, inside the rig namespace.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, mock};
use crate::compare_grabfail::torznab_feed;
use crate::compare_newznab::{RSS, generic_item, page};
use crate::compare_options::TORRENT;
use crate::http;
use crate::rig;

/// The sites: (name, what it does).
pub(crate) const SITES: [(&str, &str); 3] =
    [("apiok", "works"), ("apifail", "searches fail"), ("apioff", "disabled, tagged")];

pub(crate) const CAPS: &str = "tzcaps-all.xml";

/// The app profile added (`apioff` is put on it): every switch differs from the default's.
static PROFILE: std::sync::LazyLock<Value> = std::sync::LazyLock::new(
    || json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}),
);

/// The user agent the recorder's own searches send (counted in `indexerstats`' `userAgents`).
pub(crate) const AGENT: &str = "dredgr-rig/1.0";

pub(crate) fn site_url(n: usize) -> String {
    rig::Range::Api.site_url(n + 1, SITES[n].0)
}

/// A site of the mock: caps at `api?t=caps`; release 1's torrent served, release 2's a 404; the
/// failing site answers 500 to every search but the add's test.
fn site_config(n: usize) -> Value {
    let base = site_url(n);
    let caps = json!({"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)});
    if SITES[n].0 == "apifail" {
        // Prowlarr's add tests with `t=search&extended=1` and refuses a site failing it even with
        // `forceSave`; that test passes, every search after it fails.
        let test = json!({"path": "api", "query": "t=search&extended=1", "content_type": RSS, "body": torznab_feed(&base, &format!("{base}dl/1.torrent"))});
        return json!({"kind": "xml", "total": 0, "record": true, "routes": [caps, test], "fallback": {"status": 500, "content_type": "text/plain", "body": "internal error"}});
    }
    let routes = vec![
        caps,
        json!({"path": "dl/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT}),
        json!({"path": "dl/2.torrent", "status": 404, "content_type": "text/plain", "body": "no such torrent"}),
    ];
    let feed = torznab_feed(&base, &format!("{base}dl/1.torrent"));
    json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": feed}})
}

/// A body as kept: JSON as it is, else text (cut at 1500 characters).
fn kept_body(body: &str) -> Value {
    serde_json::from_str::<Value>(body).unwrap_or_else(|_| json!(body.chars().take(1500).collect::<String>()))
}

fn content_type(r: &http::Reply) -> Option<String> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone())
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/api"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (n, (name, _)) in SITES.iter().enumerate() {
        let r = mock("PUT", &format!("/__mock/sites/{name}"), Some(&site_config(n).to_string()));
        assert_eq!(r.status, 200, "mock rejected {name}: {}", r.body);
    }

    let data = rig::run_dir().join("prowlarr-api");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let mut steps = Vec::new();
    // `auth`: "header" (X-Api-Key), "query" (`apikey=` added) or "none".
    let mut call = |label: &str, method: &str, path: &str, auth: &str, body: Option<Value>| -> Value {
        let text = body.as_ref().map(Value::to_string);
        let url = match auth {
            "query" => rig::prowlarr_url(&format!("{path}{}apikey={key}", if path.contains('?') { '&' } else { '?' })),
            _ => rig::prowlarr_url(path),
        };
        let mut headers = vec![("Content-Type", "application/json"), ("User-Agent", AGENT)];
        if auth == "header" {
            headers.push(("X-Api-Key", key.as_str()));
        }
        let r = http::request(method, &url, &headers, text.as_deref(), 120)
            .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"));
        println!("{label}: {method} {path} ({auth}) -> {} {}", r.status, r.body.chars().take(160).collect::<String>());
        let answer = json!({"status": r.status, "contentType": content_type(&r), "body": kept_body(&r.body)});
        steps.push(
            json!({"step": label, "method": method, "path": path, "auth": auth, "request": body, "answer": answer}),
        );
        answer
    };

    call("ping", "GET", "/ping", "none", None);
    call("ping, HEAD", "HEAD", "/ping", "none", None);
    call("api versions", "GET", "/api", "header", None);
    call("api versions, no key", "GET", "/api", "none", None);
    call("status, no key", "GET", "/api/v1/system/status", "none", None);
    call("status, wrong key", "GET", "/api/v1/system/status?apikey=wrongkey", "none", None);
    call("status", "GET", "/api/v1/system/status", "header", None);
    call("status, key in the query", "GET", "/api/v1/system/status", "query", None);
    call("health, no indexers", "GET", "/api/v1/health", "header", None);
    call("indexers, none", "GET", "/api/v1/indexer", "header", None);
    call("indexer status, none", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexer stats, none", "GET", "/api/v1/indexerstats", "query", None);

    let tag = call("add a tag", "POST", "/api/v1/tag", "header", Some(json!({"label": "dash"})));
    let tag = tag["body"]["id"].as_u64().expect("tag id");
    call("app profiles, the default", "GET", "/api/v1/appprofile", "header", None);
    let profile = call("add an app profile", "POST", "/api/v1/appprofile", "header", Some(PROFILE.clone()));
    let profile = profile["body"]["id"].as_u64().expect("app profile id");
    call("app profiles", "GET", "/api/v1/appprofile", "header", None);
    call("app profiles, key in the query", "GET", "/api/v1/appprofile", "query", None);
    call("app profile", "GET", &format!("/api/v1/appprofile/{profile}"), "header", None);
    call("app profile, the default", "GET", "/api/v1/appprofile/1", "query", None);
    call("app profile, an unknown id", "GET", "/api/v1/appprofile/999", "header", None);
    call("app profiles, no key", "GET", "/api/v1/appprofile", "none", None);
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut ids = Vec::new();
    for (n, (name, _)) in SITES.iter().enumerate() {
        let mut item = generic_item(&schema, "Torznab", name, site_url(n).trim_end_matches('/'), None, None);
        if *name == "apioff" {
            item["enable"] = json!(false);
            item["tags"] = json!([tag]);
            item["appProfileId"] = json!(profile);
        }
        let added = call(&format!("add {name}"), "POST", "/api/v1/indexer?forceSave=true", "header", Some(item));
        ids.push(added["body"]["id"].as_u64().unwrap_or_else(|| panic!("{name} added: {added}")));
    }
    let (ok, fail, off) = (ids[0], ids[1], ids[2]);
    call("app profiles, with indexers", "GET", "/api/v1/appprofile", "header", None);
    call("indexers", "GET", "/api/v1/indexer", "header", None);
    call("indexer status, before searching", "GET", "/api/v1/indexerstatus", "header", None);
    call("health, before searching", "GET", "/api/v1/health", "header", None);

    let all = call("search, every indexer", "GET", "/api/v1/search?query=release&type=search", "header", None);
    call(
        "search, the working one, movies",
        "GET",
        &format!("/api/v1/search?query=release&type=search&indexerIds={ok}&categories=2000&limit=100&offset=0"),
        "header",
        None,
    );
    call(
        "search, limit 1",
        "GET",
        &format!("/api/v1/search?query=release&indexerIds={ok}&limit=1&offset=0"),
        "header",
        None,
    );
    call(
        "search, limit 1 offset 1",
        "GET",
        &format!("/api/v1/search?query=release&indexerIds={ok}&limit=1&offset=1"),
        "header",
        None,
    );
    call(
        "search, tv",
        "GET",
        &format!("/api/v1/search?query=release&type=tvsearch&indexerIds={ok}&categories=5000"),
        "header",
        None,
    );
    call(
        "search, movie by imdb",
        "GET",
        &format!("/api/v1/search?query=%7BImdbId%3Att0111161%7D&type=movie&indexerIds={ok}"),
        "header",
        None,
    );
    call("search, no query", "GET", &format!("/api/v1/search?indexerIds={ok}"), "header", None);
    call("search, all torrent indexers (-2)", "GET", "/api/v1/search?query=release&indexerIds=-2", "header", None);
    call("search, all usenet indexers (-1)", "GET", "/api/v1/search?query=release&indexerIds=-1", "header", None);
    call("search, the disabled one", "GET", &format!("/api/v1/search?query=release&indexerIds={off}"), "header", None);
    call("search, an unknown id", "GET", "/api/v1/search?query=release&indexerIds=999", "header", None);
    call(
        "search, the failing one again",
        "GET",
        &format!("/api/v1/search?query=release&indexerIds={fail}"),
        "header",
        None,
    );
    call(
        "search, unknown type",
        "GET",
        &format!("/api/v1/search?query=release&type=nonsense&indexerIds={ok}"),
        "header",
        None,
    );
    call("search, no key", "GET", "/api/v1/search?query=release", "none", None);

    let releases = all["body"].as_array().cloned().unwrap_or_default();
    let mut grabs = Vec::new();
    for title in ["Release 1", "Release 2"] {
        let link = releases
            .iter()
            .find(|r| r["title"] == title && r["indexerId"] == ok)
            .and_then(|r| r["downloadUrl"].as_str())
            .unwrap_or_else(|| panic!("{title} from the working site"));
        let r = http::request("GET", link, &[("User-Agent", AGENT)], None, 60).expect("grab");
        println!("grab {title}: {} ({} bytes)", r.status, r.body.len());
        grabs.push(json!({"title": title, "status": r.status, "contentType": content_type(&r), "torrent": r.body.as_bytes() == TORRENT.as_bytes()}));
    }
    let mut grabbed = grabs.len() as u64;
    if let Some(r) = releases.iter().find(|r| r["indexerId"] == ok) {
        call(
            "grab to a download client, none set",
            "POST",
            "/api/v1/search",
            "header",
            Some(json!({"guid": r["guid"], "indexerId": ok})),
        );
        call(
            "grab to a download client, unknown release",
            "POST",
            "/api/v1/search",
            "header",
            Some(json!({"guid": "nothing", "indexerId": ok})),
        );
        grabbed += 1;
    }
    // Prowlarr writes its history as it handles the events, after answering: the stats are read
    // once they hold every grab of the working site, failed or not.
    let asked = Instant::now();
    loop {
        let stats = api(&key, "GET", &format!("/api/v1/indexerstats?indexers={ok}"), None).json();
        let of_ok = |field: &str| stats["indexers"][0][field].as_u64().unwrap_or(0);
        if of_ok("numberOfGrabs") + of_ok("numberOfFailedGrabs") >= grabbed {
            break;
        }
        if asked.elapsed() > Duration::from_secs(30) {
            eprintln!("the history still holds fewer than {grabbed} grabs after 30 s: {stats}");
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    call("indexer status, after", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexer stats", "GET", "/api/v1/indexerstats", "query", None);
    call("indexer stats, header key", "GET", "/api/v1/indexerstats", "header", None);
    call("indexer stats, one indexer", "GET", &format!("/api/v1/indexerstats?indexers={ok}"), "header", None);
    call("indexer stats, two indexers", "GET", &format!("/api/v1/indexerstats?indexers={ok},{fail}"), "header", None);
    call("indexer stats, the tag", "GET", &format!("/api/v1/indexerstats?tags={tag}"), "header", None);
    call("indexer stats, torrent", "GET", "/api/v1/indexerstats?protocols=torrent", "header", None);
    call("indexer stats, usenet", "GET", "/api/v1/indexerstats?protocols=usenet", "header", None);
    call("indexer stats, from 2099", "GET", "/api/v1/indexerstats?startDate=2099-01-01T00:00:00Z", "header", None);
    call("indexer stats, until 2000", "GET", "/api/v1/indexerstats?endDate=2000-01-01T00:00:00Z", "header", None);
    call("indexer stats, a day", "GET", "/api/v1/indexerstats?startDate=2000-01-01&endDate=2099-12-31", "header", None);
    call("indexer stats, bad date", "GET", "/api/v1/indexerstats?startDate=yesterday", "header", None);
    call("indexer stats, no key", "GET", "/api/v1/indexerstats", "none", None);

    // Health as the scheduled check would leave it: the check run through the command API.
    let command =
        call("run the health check", "POST", "/api/v1/command", "header", Some(json!({"name": "CheckHealth"})));
    if let Some(id) = command["body"]["id"].as_u64() {
        for _ in 0..60 {
            let c = api(&key, "GET", &format!("/api/v1/command/{id}"), None).json();
            if matches!(c["status"].as_str(), Some("completed" | "failed" | "aborted")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    call("health, after", "GET", "/api/v1/health", "header", None);
    call("health, key in the query", "GET", "/api/v1/health", "query", None);
    call("test all", "POST", "/api/v1/indexer/testall", "header", None);
    call("indexer status, after test all", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexers, at the end", "GET", "/api/v1/indexer", "query", None);
    call("status, at the end", "GET", "/api/v1/system/status", "header", None);

    let doc = json!({"prowlarr": version, "sites": SITES.iter().map(|s| json!({"name": s.0, "is": s.1})).collect::<Vec<_>>(), "ids": {"apiok": ok, "apifail": fail, "apioff": off, "tag": tag, "appProfile": profile}, "grabs": grabs, "steps": steps});
    let text = serde_json::to_string_pretty(&doc)
        .expect("json")
        .replace(&key, "{APIKEY}")
        .replace(data.to_str().expect("utf-8 path"), "{DATA}")
        .replace(rig::root().to_str().expect("utf-8 path"), "{ROOT}");
    std::fs::write(dir.join("api.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// The recording replayed against dredgr's routes: each step asked of
/// dredgr as it was of Prowlarr (the key where it was sent), the answers compared route by route.
/// A route not served yet answers the router's 404 (401 without the key, as every `/api` route).
#[cfg(test)]
pub(crate) mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::Value;

    use crate::rig;

    /// The three sites in one local server, each under `/site/<name>/`, as the mock serves them
    /// (`site_config`): caps; a search without terms (the indexer's test) answered with releases;
    /// a search with terms answered too, but by `apifail` with a 500; release 1's torrent, release
    /// 2's a 404. Two more for dredgr's answer list: `hist` answers 503 to `q=fail` and a feed
    /// without releases (holding its API key) to a search without terms; `nz` answers a
    /// Newznab feed that also states seeders; `aged` two releases, one published a day before the
    /// answer list's held clock and one a second earlier.
    pub(crate) async fn serve_sites() -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let target =
                                String::from_utf8_lossy(&buf[..end]).split(' ').nth(1).unwrap_or("").to_string();
                            buf.drain(..end + 4);
                            let name = target.trim_start_matches("/site/").split('/').next().unwrap_or("").to_string();
                            let base = format!("http://{addr}/site/{name}/");
                            let (status, body) = if target.contains("t=caps") {
                                (200, super::page(super::CAPS))
                            } else if target.ends_with("/dl/1.torrent") {
                                (200, crate::compare_options::TORRENT.to_string())
                            } else if target.ends_with("/dl/2.torrent") {
                                (404, "no such torrent".to_string())
                            } else if name == "apifail" && target.contains("q=") {
                                (500, "internal error".to_string())
                            } else if name == "hist" && target.contains("q=fail") {
                                (503, "down".to_string())
                            } else if name == "hist" && !target.contains("q=") {
                                (200, "<rss version=\"2.0\"><channel><title>none for site-KEY-123</title></channel></rss>".into())
                            } else if name == "aged" {
                                let item = |n: u32, date: &str| {
                                    format!(
                                        "<item><title>Release {n}</title><guid>{n}</guid><pubDate>{date}</pubDate><enclosure url=\"{base}dl/{n}.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item>"
                                    )
                                };
                                (
                                    200,
                                    format!(
                                        "<rss version=\"2.0\"><channel>{}{}</channel></rss>",
                                        item(1, "Wed, 31 Dec 2025 00:00:00 +0000"),
                                        item(2, "Tue, 30 Dec 2025 23:59:59 +0000")
                                    ),
                                )
                            } else if name == "nz" {
                                (
                                    200,
                                    format!(
                                        "<rss version=\"2.0\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"><channel><item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"{base}dl/1.nzb\" length=\"5\" type=\"application/x-nzb\"/><newznab:attr name=\"category\" value=\"5000\"/><newznab:attr name=\"usenetdate\" value=\"Mon, 09 Nov 2026 22:00:00 +0000\"/><newznab:attr name=\"seeders\" value=\"9\"/></item></channel></rss>"
                                    ),
                                )
                            } else {
                                (200, super::torznab_feed(&base, &format!("{base}dl/1.torrent")))
                            };
                            let answer = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                            if s.write_all(answer.as_bytes()).await.is_err() {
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

    /// A request to dredgr's own API with the key and a JSON body: its status and body.
    async fn native(state: &Arc<State>, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let req = hyper::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k")
            .header("content-type", "application/json");
        let answer =
            api::handle(Arc::clone(state), req.body(Full::new(Bytes::from(body.to_string()))).expect("request")).await;
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// A GET of `path` (a feed or a download link, its own key or token in it) sent as `agent`:
    /// its status and body as text.
    async fn get_as(state: &Arc<State>, path: &str, agent: &str) -> (u16, String) {
        let req = hyper::Request::builder().uri(path).header("host", "localhost:9696").header("user-agent", agent);
        let answer = api::handle(Arc::clone(state), req.body(Full::new(Bytes::new())).expect("request")).await;
        let status = answer.status().as_u16();
        (status, String::from_utf8_lossy(&answer.into_body().collect().await.expect("body").to_bytes()).into_owned())
    }

    /// Prowlarr's recorded IndexerResource made comparable with dredgr's: `added` left out (dredgr
    /// does not keep it), the fields' help texts left out (Prowlarr's form's), a disabled
    /// indexer's empty `indexerUrls` its address (`verify/EXPLAINED.toml`:
    /// `prowlarr-api-indexers`).
    fn comparable(mut want: Value) -> Value {
        let o = want.as_object_mut().expect("an IndexerResource");
        o.remove("added");
        let url = o["fields"]
            .as_array()
            .and_then(|f| f.iter().find(|f| f["name"] == "baseUrl"))
            .map(|f| f["value"].clone())
            .expect("baseUrl");
        if o["indexerUrls"] == serde_json::json!([""]) {
            o.insert("indexerUrls".into(), serde_json::json!([url]));
        }
        for f in o.get_mut("fields").and_then(Value::as_array_mut).expect("fields") {
            let f = f.as_object_mut().expect("a field");
            f.remove("helpText");
            f.remove("helpTextWarning");
        }
        want
    }

    /// The answer's status, content type's essence and body (JSON, else the text as a string).
    async fn ask(state: &Arc<State>, method: &str, path: &str, auth: &str) -> (u16, Option<String>, Value) {
        let uri = match auth {
            "query" => format!("{path}{}apikey=k", if path.contains('?') { '&' } else { '?' }),
            _ => path.to_string(),
        };
        let mut req = hyper::Request::builder().method(method).uri(uri).header("host", "localhost:9696");
        if auth == "header" {
            req = req.header("X-Api-Key", "k");
        }
        let answer = api::handle(Arc::clone(state), req.body(Full::new(Bytes::new())).expect("request")).await;
        let status = answer.status().as_u16();
        let ct = answer
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or("").trim().to_string());
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (status, ct, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// The SystemResource fields whose values are dredgr's own (`verify/EXPLAINED.toml`:
    /// `prowlarr-api-system-status`) or the machine's (os, container, terminal): of the same JSON
    /// type as Prowlarr's. Every other field has Prowlarr's value.
    const STATUS_OWN: [&str; 19] = [
        "appName",
        "instanceName",
        "version",
        "buildTime",
        "isDebug",
        "isProduction",
        "isUserInteractive",
        "startupPath",
        "osName",
        "osVersion",
        "isNetCore",
        "isDocker",
        "isContainerized",
        "branch",
        "databaseVersion",
        "migrationVersion",
        "runtimeVersion",
        "runtimeName",
        "packageUpdateMechanism",
    ];

    /// Seconds since the epoch of `2026-11-29T19:08:36Z` (UTC, as both write them).
    fn chrono_secs(text: &str) -> i64 {
        let n = |r: std::ops::Range<usize>| {
            text.get(r).and_then(|v| v.parse::<i64>().ok()).unwrap_or_else(|| panic!("a time: {text}"))
        };
        let (y, m, d) = (n(0..4), n(5..7), n(8..10));
        // Days from the civil date (Howard Hinnant's algorithm).
        let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * m + 2) / 5 + d - 1;
        let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
        days * 86_400 + n(11..13) * 3600 + n(14..16) * 60 + n(17..19)
    }

    fn kind(v: &Value) -> &'static str {
        match v {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }

    #[tokio::test]
    async fn prowlarrs_api_answers_as_recorded() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/api/api.json"));
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare api`", path.display())),
        )
        .expect("json");
        let dir = std::env::temp_dir().join(format!("dredgr-api-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let limits =
            dredgr_server::transport::Limits { spacing: std::time::Duration::from_millis(20), ..Default::default() };
        let system = System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            limits,
            ..System::default()
        };
        let sites = serve_sites().await;
        let site = |n: usize| super::site_url(n).trim_end_matches('/').to_string();
        let local = |n: usize| format!("http://{sites}/site/{}", super::SITES[n].0);
        let golden: Value = serde_json::from_str(
            &(0..super::SITES.len()).fold(golden.to_string(), |t, n| t.replace(&site(n), &local(n))),
        )
        .expect("json");
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(5).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
        let (mut compared, mut not_served) = (0, 0);
        for step in golden["steps"].as_array().expect("steps") {
            let (name, method, path, auth) = (
                step["step"].as_str().expect("step"),
                step["method"].as_str().expect("method"),
                step["path"].as_str().expect("path"),
                step["auth"].as_str().expect("auth"),
            );
            let want = &step["answer"];
            let (want_status, want_ct) = (
                want["status"].as_u64().expect("status") as u16,
                want["contentType"].as_str().map(|v| v.split(';').next().unwrap_or("").trim().to_string()),
            );
            let (status, ct, body) = ask(&state, method, path, auth).await;
            let route = path.split('?').next().unwrap_or(path);
            if name == "add a tag" {
                assert_eq!(
                    native(&state, "POST", "/dredgr/v1/tags", &serde_json::json!({"label": "dash"})).await.0,
                    201,
                    "{name}"
                );
            } else if name == "add an app profile" {
                let (s, b) = native(&state, "POST", "/dredgr/v1/syncprofiles", &super::PROFILE).await;
                assert_eq!((s, &b["id"]), (201, &golden["ids"]["appProfile"]), "{name}: {b}");
            } else if let Some(site) = name.strip_prefix("add ") {
                let n = super::SITES.iter().position(|s| s.0 == site).expect("a site");
                let off = site == "apioff";
                let input = serde_json::json!({"name": site, "kind": "torznab", "baseUrl": local(n), "enable": !off, "tags": if off { vec![1] } else { vec![] }, "syncProfileId": if off { golden["ids"]["appProfile"].clone() } else { serde_json::json!(1) }});
                let (s, b) = native(&state, "POST", "/dredgr/v1/indexers", &input).await;
                assert_eq!((s, b["id"].as_u64()), (201, step["answer"]["body"]["id"].as_u64()), "{name}: {b}");
            } else if name == "search, every indexer" {
                for grab in golden["grabs"].as_array().expect("grabs") {
                    let title = grab["title"].as_str().expect("title");
                    let link = body
                        .as_array()
                        .and_then(|b| b.iter().find(|r| r["title"] == title))
                        .and_then(|r| r["downloadUrl"].as_str())
                        .unwrap_or_else(|| panic!("{name}: {title} in {body}"));
                    let path = link
                        .strip_prefix("http://localhost:9696")
                        .unwrap_or_else(|| panic!("{name}: a link on dredgr: {link}"));
                    let (status, got) = get_as(&state, path, super::AGENT).await;
                    // Prowlarr's 410 for the site's 404 is dredgr's 404 (`grab-gone-404`).
                    let want = match grab["status"].as_u64().expect("status") {
                        410 => 404,
                        s => s as u16,
                    };
                    assert_eq!(
                        (status, got == crate::compare_options::TORRENT),
                        (want, grab["torrent"] == true),
                        "{name}: {grab}"
                    );
                }
            }
            let served = matches!(
                (method, route),
                (
                    _,
                    "/ping"
                        | "/api"
                        | "/api/v1/system/status"
                        | "/api/v1/indexerstatus"
                        | "/api/v1/indexer/testall"
                        | "/api/v1/health"
                        | "/api/v1/indexerstats"
                        | "/api/v1/search"
                ) | ("GET", "/api/v1/indexer" | "/api/v1/appprofile")
            ) || (method == "GET" && route.starts_with("/api/v1/appprofile/"));
            if !served {
                // Not served: tags, indexers' and app profiles' editing, commands
                // (`prowlarr-api-tier-3`).
                not_served += 1;
                if auth == "none" {
                    assert_eq!((status, ct, body), (401, None, Value::String(String::new())), "{name}");
                } else if route == "/api/v1/indexer" || route == "/api/v1/appprofile" {
                    // A route served for another method: 405, pointing to dredgr's own API.
                    assert_eq!((status, ct.as_deref()), (405, Some("application/json")), "{name}: {body}");
                    assert!(body["message"].as_str().is_some_and(|m| m.contains("/dredgr/v1")), "{name}: {body}");
                } else {
                    assert_eq!((status, ct.as_deref()), (404, Some("application/json")), "{name}: {body}");
                    assert!(body["message"].as_str().is_some_and(|m| m.contains(route)), "{name}: {body}");
                }
                continue;
            }
            compared += 1;
            if route == "/api/v1/search" && method == "POST" {
                // No download clients in dredgr: always Prowlarr's answer without one, also for a
                // release Prowlarr no longer has (its 404; `prowlarr-api-search`).
                assert_eq!((status, ct.as_deref()), (500, Some("application/json")), "{name}: {body}");
                assert!(
                    body["message"].as_str().is_some_and(|m| m.contains("download clients"))
                        && body["description"].is_string(),
                    "{name}: {body}"
                );
                continue;
            }
            assert_eq!((status, &ct), (want_status, &want_ct), "{name}: {body}");
            if route == "/api/v1/search" && status == 400 {
                // Prowlarr's message; its description a stack trace, dredgr's the reasons.
                assert_eq!(body["message"], want["body"]["message"], "{name}: {body}");
                assert!(
                    body["description"]
                        .as_str()
                        .is_some_and(|d| d.starts_with("No selected indexer can be asked now: ")),
                    "{name}: {body}"
                );
                continue;
            }
            if route.starts_with("/api/v1/appprofile/") && status == 404 {
                // Prowlarr's message; its description a stack trace, dredgr's where to look.
                assert_eq!(body["message"], want["body"]["message"], "{name}: {body}");
                assert!(body["description"].is_string(), "{name}: {body}");
                continue;
            }
            if method == "HEAD" || status != 200 {
                if let Some(w) = want["body"].as_object().filter(|_| status != 200) {
                    // ASP.NET's validation answer; its trace id is the request's.
                    let mut w = w.clone();
                    w.remove("traceId");
                    assert_eq!(body, Value::Object(w), "{name}");
                } else {
                    assert!(
                        status == 200 || body == Value::String(String::new()),
                        "{name}: an empty body, as Prowlarr's: {body}"
                    );
                }
                continue;
            }
            let want = &want["body"];
            if route == "/api/v1/indexer" {
                let want: Vec<Value> = want.as_array().expect("a list").iter().cloned().map(comparable).collect();
                assert_eq!(body.as_array().map(Vec::len), Some(want.len()), "{name}: {body}");
                for (got, want) in body.as_array().expect("a list").iter().zip(&want) {
                    assert_eq!(got, want, "{name}");
                }
                continue;
            }
            if route == "/api/v1/indexerstatus" {
                // The times are this run's: the same fields, and the same back-off after the
                // failure as Prowlarr's.
                let (got, want) = (body.as_array().expect("a list"), want.as_array().expect("a list"));
                assert_eq!(got.len(), want.len(), "{name}: {body}");
                let span = |v: &Value| {
                    let t = |f: &str| chrono_secs(v[f].as_str().unwrap_or_else(|| panic!("{name}: {f} in {v}")));
                    (t("disabledTill") - t("mostRecentFailure"), t("mostRecentFailure") - t("initialFailure"))
                };
                for (g, w) in got.iter().zip(want) {
                    assert_eq!(
                        g.as_object().map(|o| o.keys().collect::<Vec<_>>()),
                        w.as_object().map(|o| o.keys().collect::<Vec<_>>()),
                        "{name}: {g} against {w}"
                    );
                    assert_eq!((&g["indexerId"], span(g)), (&w["indexerId"], span(w)), "{name}");
                }
                continue;
            }
            if route == "/api/v1/health" {
                // dredgr's sentences, Prowlarr's check names and levels; no `wikiUrl`
                // (`prowlarr-api-health`).
                let (got, want) = (body.as_array().expect("a list"), want.as_array().expect("a list"));
                assert_eq!(got.len(), want.len(), "{name}: {body}");
                for (g, w) in got.iter().zip(want) {
                    assert_eq!(
                        (&g["source"], &g["type"], g.as_object().map(|o| o.len())),
                        (&w["source"], &w["type"], Some(3)),
                        "{name}: {g} against {w}"
                    );
                    let named = w["message"].as_str().and_then(|m| m.rsplit(": ").next()).expect("a message naming");
                    assert!(g["message"].as_str().is_some_and(|m| m.contains(named)), "{name}: {g} names {named}");
                }
                continue;
            }
            if route == "/api/v1/indexerstats" {
                // The times are this run's: numbers. No hosts (`prowlarr-api-indexerstats`).
                let (mut got, mut want) = (body.clone(), want.clone());
                want["hosts"] = serde_json::json!([]);
                for v in [&mut got, &mut want] {
                    for ix in v["indexers"].as_array_mut().expect("indexers") {
                        for f in ["averageResponseTime", "averageGrabResponseTime"] {
                            assert!(ix[f].is_u64(), "{name}: {f} in {ix}");
                            ix[f] = Value::Null;
                        }
                    }
                }
                assert_eq!(got, want, "{name}");
                continue;
            }
            if route == "/api/v1/search" {
                // The ages are this run's (numbers); the download links dredgr's own, grabbed
                // above (`prowlarr-api-search`).
                let (mut got, mut want) = (body.clone(), want.clone());
                for (v, host) in [(&mut got, "localhost:9696"), (&mut want, "127.0.0.1:9696")] {
                    for r in v.as_array_mut().expect("a list") {
                        for f in ["age", "ageHours", "ageMinutes"] {
                            assert!(r[f].is_number(), "{name}: {f} in {r}");
                            r[f] = Value::Null;
                        }
                        let link = r["downloadUrl"].as_str().expect("downloadUrl").to_string();
                        assert!(
                            link.starts_with(&format!("http://{host}/{}/download", r["indexerId"])),
                            "{name}: {link}"
                        );
                        r["downloadUrl"] = Value::Null;
                    }
                }
                assert_eq!(got, want, "{name}");
                continue;
            }
            if route != "/api/v1/system/status" {
                assert_eq!(&body, want, "{name}");
                continue;
            }
            let (got, want) = (body.as_object().expect("an object"), want.as_object().expect("an object"));
            assert_eq!(
                got.keys().collect::<Vec<_>>(),
                want.keys().collect::<Vec<_>>(),
                "{name}: Prowlarr's fields, no others"
            );
            for (field, w) in want {
                let g = &got[field];
                if STATUS_OWN.contains(&field.as_str()) || field == "startTime" {
                    assert_eq!(kind(g), kind(w), "{name}: {field} {g} against {w}");
                } else if field == "appData" {
                    assert_eq!(g.as_str(), Some(dir.display().to_string().as_str()), "{name}: {field}");
                } else {
                    assert_eq!(g, w, "{name}: {field}");
                }
            }
            assert_eq!(
                got["version"].as_str(),
                Some(env!("CARGO_PKG_VERSION")),
                "{name}: dredgr's version (Homarr shows it)"
            );
        }
        assert_eq!((compared, compared + not_served), (58, golden["steps"].as_array().map_or(0, Vec::len)));
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
