//! `cargo xt compare barepaths` (issue #2): what the pinned Prowlarr answers for an indexer's
//! bare path, `GET` and `HEAD` of `/<id>` and `/<id>/` (a client's connection test
//! asks it before `/<id>/api`), with sign-in required or not, and under a URL base.
//!
//! Prowlarr runs with the rig's two indexers; its `config.xml` is changed between starts for
//! each mode of [`MODES`]. Each answer is kept as its status, `Location` and content type, and
//! its body as `html` (a page), `empty` or its first bytes. Each mode also asks `GET` of
//! `/<id>` and `/<id>/` as a background request of a browser ([`XHR`]: `X-Requested-With:
//! XMLHttpRequest` as a header or in the query, and spellings that probe how exactly either is
//! matched), which Prowlarr 3.0.2 and later answer signed out with 401 instead of the 302 to its
//! sign-in page. Written to
//! `verify/golden/<prowlarr>/api/barepaths.json`; replayed against dredgr by `replay` below.
//! Nothing leaves loopback; the run happens inside the rig namespace.

use std::io::{Read as _, Write as _};

use serde_json::{Value, json};

use crate::arr;
use crate::baseline::set_site;
use crate::rig;

/// Each mode: its name, `AuthenticationMethod`, `AuthenticationRequired`, `UrlBase`.
const MODES: [(&str, &str, &str, &str); 4] = [
    ("required", "Forms", "Enabled", ""),
    ("local", "Forms", "DisabledForLocalAddresses", ""),
    ("required-base", "Forms", "Enabled", "/prowlarr"),
    ("local-base", "Forms", "DisabledForLocalAddresses", "/prowlarr"),
];

/// The paths asked after the URL base; `{id}` is an indexer of the rig, `999` none.
pub const PATHS: [&str; 7] = ["/{id}", "/{id}/", "/{id}?t=caps", "/999", "/999/", "/", "/login"];

/// Each background-request probe: its name, the query it adds, the `X-Requested-With` headers
/// it sends.
pub const XHR: [(&str, &str, &[&str]); 9] = [
    ("header", "", &["XMLHttpRequest"]),
    ("header-lower-value", "", &["xmlhttprequest"]),
    ("header-twice", "", &["XMLHttpRequest", "XMLHttpRequest"]),
    ("query", "X-Requested-With=XMLHttpRequest", &[]),
    ("query-lower-key", "x-requested-with=XMLHttpRequest", &[]),
    ("query-lower-value", "X-Requested-With=xmlhttprequest", &[]),
    ("query-encoded-key", "X%2DRequested%2DWith=XMLHttpRequest", &[]),
    ("query-twice", "X-Requested-With=XMLHttpRequest&X-Requested-With=XMLHttpRequest", &[]),
    ("header-and-other-query", "X-Requested-With=other", &["XMLHttpRequest"]),
];

/// The paths the background-request probes ask after the URL base.
pub const XHR_PATHS: [&str; 2] = ["/{id}", "/{id}/"];

/// `path` with `query` added to its own query, if any.
pub fn with_query(path: &str, query: &str) -> String {
    match (query.is_empty(), path.contains('?')) {
        (true, _) => path.to_string(),
        (false, true) => format!("{path}&{query}"),
        (false, false) => format!("{path}?{query}"),
    }
}

/// One answer as kept: status, `Location`, content type's essence, the body's kind.
pub fn kept(status: u16, location: Option<&str>, content_type: Option<&str>, body: &[u8]) -> Value {
    let text = String::from_utf8_lossy(body);
    let kind = if body.is_empty() {
        "empty".to_string()
    } else if text.trim_start().to_ascii_lowercase().starts_with("<!doctype html") {
        "html".to_string()
    } else {
        format!("other: {}", text.chars().take(60).collect::<String>())
    };
    let essence = content_type.map(|c| c.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
    json!({"status": status, "location": location, "type": essence, "body": kind})
}

/// A request as a client sends it, no redirect followed, over a plain socket.
fn ask(method: &str, path: &str, xhr: &[&str]) -> Value {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", rig::PROWLARR_PORT)).expect("connect to Prowlarr");
    s.set_read_timeout(Some(std::time::Duration::from_secs(20))).expect("timeout");
    let xhr: String = xhr.iter().map(|v| format!("X-Requested-With: {v}\r\n")).collect();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: */*\r\n{xhr}Connection: close\r\n\r\n",
        rig::PROWLARR_PORT
    )
    .expect("send");
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).expect("read the answer");
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("a header block");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut body = raw[split + 4..].to_vec();
    let header = |name: &str| {
        head.lines().skip(1).find_map(|l| {
            l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
        })
    };
    if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        body = dechunk(&body);
    }
    let status: u16 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).expect("a status");
    kept(status, header("location").as_deref(), header("content-type").as_deref(), &body)
}

fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = b.windows(2).position(|w| w == b"\r\n") {
        let size = usize::from_str_radix(String::from_utf8_lossy(&b[..eol]).split(';').next().unwrap_or("").trim(), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        out.extend_from_slice(&b[eol + 2..eol + 2 + size]);
        b = &b[eol + 2 + size + 2..];
    }
    out
}

/// `config.xml` with `key` set to `value`.
fn set(xml: &str, key: &str, value: &str) -> String {
    let open = format!("<{key}>");
    let close = format!("</{key}>");
    match (xml.find(&open), xml.find(&close)) {
        (Some(a), Some(b)) => format!("{}{open}{value}{}", &xml[..a], &xml[b..]),
        _ => match xml.find(&format!("<{key} />")).or_else(|| xml.find(&format!("<{key}/>"))) {
            Some(a) => {
                let end = a + xml[a..].find("/>").expect("an empty element") + 2;
                format!("{}{open}{value}{close}{}", &xml[..a], &xml[end..])
            }
            None => xml.replacen("</Config>", &format!("  {open}{value}{close}\n</Config>"), 1),
        },
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let sites = arr::sites();
    for s in &sites {
        set_site(&s.name, json!({"kind": s.kind, "total": 10}));
    }
    let id = sites[0].id;
    let mut prowlarr = arr::start_prowlarr(&sites);
    let data = rig::run_dir().join("arr/prowlarr");
    let mut modes = Vec::new();
    for (name, method, required, base) in MODES {
        prowlarr.proc.stop();
        let mut xml = std::fs::read_to_string(data.join("config.xml")).expect("config.xml");
        for (k, v) in [("AuthenticationMethod", method), ("AuthenticationRequired", required), ("UrlBase", base)] {
            xml = set(&xml, k, v);
        }
        std::fs::write(data.join("config.xml"), xml).expect("config.xml");
        prowlarr = rig::start_prowlarr_at(&data).into();
        let mut answers = Vec::new();
        for path in PATHS {
            let path = path.replace("{id}", &id.to_string());
            for m in ["GET", "HEAD"] {
                let a = ask(m, &format!("{base}{path}"), &[]);
                eprintln!("{name}: {m} {base}{path} -> {} {} {}", a["status"], a["location"], a["body"]);
                answers.push(json!({"method": m, "path": path, "answer": a}));
            }
        }
        let mut xhr = Vec::new();
        for path in XHR_PATHS {
            let path = path.replace("{id}", &id.to_string());
            for (probe, query, header) in XHR {
                let path = with_query(&path, query);
                let a = ask("GET", &format!("{base}{path}"), header);
                eprintln!("{name}: {probe} GET {base}{path} -> {} {} {}", a["status"], a["location"], a["body"]);
                xhr.push(json!({"probe": probe, "method": "GET", "path": path, "headers": header, "answer": a}));
            }
        }
        modes.push(json!({"mode": name, "authenticationMethod": method, "authenticationRequired": required, "urlBase": base, "answers": answers, "xhr": xhr}));
    }
    let doc = json!({"prowlarr": version, "indexer": id, "modes": modes});
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/api"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&prowlarr.key, "{PROWLARR_KEY}");
    std::fs::write(dir.join("barepaths.json"), text + "\n").expect("write golden");
    eprintln!("\nwritten to {}", dir.join("barepaths.json").display());
    true
}

/// Prowlarr's recorded answers replayed against dredgr's routes in-process, with dredgr's
/// sign-in set as each mode's (`forms` with a user; the request from loopback, as recorded).
/// Compared: `GET` of `/<id>`, `/<id>?t=caps` and `/999` (status, `Location`'s path, type,
/// body). Declared (`verify/EXPLAINED.toml`, `bare-indexer-path`): `HEAD` answered as `GET`
/// (Prowlarr: 401 to every `HEAD`, also signed in or local), and `/<id>/` signed in or local
/// sent to the GUI (302) where Prowlarr gives its page. `/` and `/login` are dredgr's GUI's
/// own, recorded only for reference. `/<id>/api` stays the feed. Every background-request probe
/// is compared the same way.
#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use dredgr_server::auth::{Hash, Method, Required, User};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::Value;

    use crate::rig;

    fn state(url_base: &str, required: Required) -> Arc<State> {
        let system = System::default();
        {
            let mut s = system.settings.lock().expect("settings");
            s.values.authentication_method = Method::Forms;
            s.values.authentication_required = required;
        }
        system.auth.set(Some(User { username: "user".into(), hash: Arc::new(Hash::new("password").expect("hash")) }));
        Arc::new(State {
            api_key: "k".into(),
            url_base: url_base.into(),
            deadline: std::time::Duration::from_secs(5).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        })
    }

    async fn ask(state: &Arc<State>, method: &str, path: &str) -> Value {
        ask_with(state, method, path, &[]).await
    }

    async fn ask_with(state: &Arc<State>, method: &str, path: &str, xhr: &[&str]) -> Value {
        let mut req = hyper::Request::builder().method(method).uri(path).header("host", "127.0.0.1:9696");
        for v in xhr {
            req = req.header("x-requested-with", *v);
        }
        let req = req.body(Full::new(Bytes::new())).expect("request");
        let r = api::handle_from(Arc::clone(state), req, Some([127, 0, 0, 1].into())).await;
        let status = r.status().as_u16();
        let location = r.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
        let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
        let gzip = r.headers().get("content-encoding").is_some();
        assert!(!gzip, "{path}: gzip not asked for");
        let body = r.into_body().collect().await.expect("body").to_bytes();
        let body = if method == "HEAD" { Bytes::new() } else { body };
        super::kept(status, location.as_deref(), ct.as_deref(), &body)
    }

    #[tokio::test]
    async fn prowlarrs_bare_indexer_paths_as_recorded() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/api/barepaths.json"));
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare barepaths`", path.display())),
        )
        .expect("json");
        let id = golden["indexer"].as_u64().expect("indexer");
        let (mut compared, mut xhr_compared, mut background) = (0, 0, 0);
        for mode in golden["modes"].as_array().expect("modes") {
            let base = mode["urlBase"].as_str().expect("urlBase");
            let required = match mode["authenticationRequired"].as_str() {
                Some("Enabled") => Required::Enabled,
                _ => Required::DisabledForLocalAddresses,
            };
            let s = state(base, required);
            for a in mode["answers"].as_array().expect("answers") {
                let (method, p) = (a["method"].as_str().expect("method"), a["path"].as_str().expect("path"));
                let mut want = a["answer"].clone();
                if let Some(l) = want["location"].as_str() {
                    // Prowlarr's is absolute; dredgr's redirects name the path only.
                    want["location"] = Value::from(l.strip_prefix("http://127.0.0.1:9696").expect("a rig URL"));
                }
                let got = ask(&s, method, &format!("{base}{p}")).await;
                let mode_name = mode["mode"].as_str().unwrap_or("");
                if p == "/" || p == "/login" {
                    continue;
                }
                if method == "HEAD" {
                    assert_eq!(want["status"], 401, "{mode_name}: Prowlarr's HEAD {p} as recorded");
                    let get = ask(&s, "GET", &format!("{base}{p}")).await;
                    assert_eq!(
                        (&got["status"], &got["location"], &got["type"]),
                        (&get["status"], &get["location"], &get["type"]),
                        "{mode_name}: HEAD {base}{p} as GET"
                    );
                    assert_eq!(got["body"], "empty", "{mode_name}: HEAD {base}{p}");
                    continue;
                }
                if p.ends_with('/') && want["status"] == 200 {
                    assert_eq!(
                        (got["status"].as_u64(), got["location"].as_str()),
                        (Some(302), Some(format!("{base}/").as_str())),
                        "{mode_name}: GET {base}{p}"
                    );
                    continue;
                }
                assert_eq!(got, want, "{mode_name}: GET {base}{p}");
                compared += 1;
            }
            for a in mode["xhr"].as_array().expect("xhr") {
                let (probe, p) = (a["probe"].as_str().expect("probe"), a["path"].as_str().expect("path"));
                let headers: Vec<&str> =
                    a["headers"].as_array().expect("headers").iter().map(|h| h.as_str().expect("header")).collect();
                let mut want = a["answer"].clone();
                if let Some(l) = want["location"].as_str() {
                    want["location"] = Value::from(l.strip_prefix("http://127.0.0.1:9696").expect("a rig URL"));
                }
                let got = ask_with(&s, "GET", &format!("{base}{p}"), &headers).await;
                let mode_name = mode["mode"].as_str().unwrap_or("");
                if p.split('?').next().is_some_and(|p| p.ends_with('/')) && want["status"] == 200 {
                    assert_eq!(
                        (got["status"].as_u64(), got["location"].as_str()),
                        (Some(302), Some(format!("{base}/").as_str())),
                        "{mode_name} {probe}: GET {base}{p}"
                    );
                    continue;
                }
                assert_eq!(got, want, "{mode_name} {probe}: GET {base}{p}");
                xhr_compared += 1;
                background += usize::from(want["status"] == 401);
            }
            // The feed's routes as before: `/<id>/api` and `/<id>/download` are never the GUI.
            for p in [
                format!("{base}/{id}/api?t=caps&apikey=k"),
                format!("{base}/{id}/api?t=caps"),
                format!("{base}/{id}/download?link=x&apikey=k"),
            ] {
                let got = ask(&s, "GET", &p).await;
                assert_ne!(got["type"], "text/html", "{p}: {got}");
                assert_ne!(got["status"], 302, "{p}: {got}");
            }
        }
        // Signed out: five GET paths a mode; local: three (the two `/<id>/` declared).
        assert_eq!(compared, 2 * 5 + 2 * 3, "answers compared");
        // Signed out: both paths of every probe; local: `/<id>` only (`/<id>/` declared).
        assert_eq!(xhr_compared, (2 * 2 + 2) * super::XHR.len(), "background-request probes compared");
        assert_eq!(
            background,
            2 * 2 * 5,
            "answered 401: header, query, query-lower-key, query-encoded-key, header-and-other-query"
        );
    }
}
