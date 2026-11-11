//! Where the server's CPU goes around the engine: the real request path (`api::handle`, hyper,
//! the transport, the engine, the feed writer) in this process, against `dredgr-mock`, with
//! sequential searches from a plain HTTP client, under the sampling profiler of `sampler/`.
//!
//! Only inside the rig (it runs dredgr and talks to the mock on 127.0.3.x):
//! ```text
//! CARGO_TARGET_DIR=target/prof RUSTFLAGS="-C force-frame-pointers=yes" \
//!     cargo build --release -p dredgr-mock -p dredgr-server --example serve_profile
//! rig/in.sh target/prof/release/examples/serve_profile html 20
//! ```
//! Arguments: `html` or `json`, and seconds of load. 250 sites on their own loopback addresses,
//! so the 2 s host spacing allows 125 searches a second.

mod sampler;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dredgr_server::api::{self, State};
use dredgr_server::config::IndexerConfig;
use dredgr_server::indexer::Indexer;
use dredgr_server::links::LinkKey;
use dredgr_server::transport::HostQueue;
use dredgr_server::tz::LocalZone;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;

const SITES: usize = 250;
const MOCK_PORT: u16 = 18100;
const PORT: u16 = 18299;
const KEY: &str = "profilekey";

fn main() {
    assert_eq!(std::env::var("DREDGR_CONTAINED").as_deref(), Ok("1"), "run inside the rig: rig/in.sh ...");
    let kind = std::env::args().nth(1).unwrap_or_else(|| "html".into());
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let root = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let dir = std::env::temp_dir().join(format!("dredgr-serve-profile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");

    // The mock, with one site per indexer.
    let sites: serde_json::Map<String, serde_json::Value> = (0..SITES).map(|i| (format!("{kind}{i}"), serde_json::json!({"kind": kind, "total": 100}))).collect();
    let sites_file = dir.join("sites.json");
    std::fs::write(&sites_file, serde_json::Value::Object(sites).to_string()).expect("sites file");
    let mock_bin = root.join("target/prof/release/dredgr-mock");
    let mock_bin = if mock_bin.exists() { mock_bin } else { root.join("target/release/dredgr-mock") };
    let mut mock = std::process::Command::new(mock_bin)
        .args(["--listen", &format!("0.0.0.0:{MOCK_PORT}"), "--sites", sites_file.to_str().expect("path")])
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("start dredgr-mock");
    std::thread::sleep(Duration::from_millis(300));

    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("runtime");
    let indexers: HashMap<u32, Arc<Indexer>> = (0..SITES)
        .map(|i| {
            let id = i as u32 + 1;
            let cfg = IndexerConfig {
                id,
                name: format!("{kind}{i}"),
                definition: root.join(format!("rig/defs/dredgrbench{kind}.yml")),
                base_url: format!("http://127.0.3.{}:{MOCK_PORT}/site/{kind}{i}/", i + 1),
                settings: Vec::new(),
            };
            (id, Arc::new(Indexer::new(cfg)))
        })
        .collect();
    let state = Arc::new(State {
        api_key: KEY.into(),
        url_base: String::new(),
        deadline: Duration::from_secs(30),
        indexers,
        hosts: HostQueue::default(),
        zone: LocalZone::utc(),
        links: LinkKey::from_bytes([7; 32]),
    });
    let st = Arc::clone(&state);
    runtime.spawn(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await.expect("bind");
        loop {
            let (stream, _) = listener.accept().await.expect("accept");
            let _ = stream.set_nodelay(true);
            let state = Arc::clone(&st);
            tokio::spawn(async move {
                let service = service_fn(move |req| {
                    let state = Arc::clone(&state);
                    async move { Ok::<_, std::convert::Infallible>(api::handle(state, req).await) }
                });
                let _ = http1::Builder::new().keep_alive(true).serve_connection(TokioIo::new(stream), service).await;
            });
        }
    });
    std::thread::sleep(Duration::from_millis(200));

    let mut conn = std::net::TcpStream::connect(("127.0.0.1", PORT)).expect("connect");
    conn.set_nodelay(true).expect("nodelay");
    let mut search = |id: usize, q: &str| -> usize {
        let req = format!("GET /{id}/api?t=search&q={q}&apikey={KEY} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n\r\n");
        conn.write_all(req.as_bytes()).expect("write");
        read_response(&mut conn)
    };
    // Warm up: every indexer compiles its definition and opens its connection.
    for i in 1..=SITES {
        assert!(search(i, "warm") > 10_000, "indexer {i}: short answer");
    }
    std::thread::sleep(Duration::from_millis(2100));
    let mut n = 0usize;
    let t = Instant::now();
    sampler::profile(&format!("server, {kind} searches"), || {
        let mut i = 0;
        while t.elapsed().as_secs() < secs {
            i = i % SITES + 1;
            // A search per indexer at most every 2.1 s, as the bench does.
            search(i, &format!("q{n}"));
            n += 1;
            if i == SITES {
                std::thread::sleep(Duration::from_millis(2100));
            }
        }
    });
    eprintln!("{n} searches in {:.1} s", t.elapsed().as_secs_f64());
    let _ = mock.kill();
    let _ = mock.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// One HTTP/1.1 response with `content-length`; returns the body length.
fn read_response(conn: &mut std::net::TcpStream) -> usize {
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut chunk = [0u8; 65536];
    loop {
        let n = conn.read(&mut chunk).expect("read");
        assert!(n > 0, "connection closed");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).expect("content-length");
            while buf.len() < end + 4 + len {
                let n = conn.read(&mut chunk).expect("read");
                assert!(n > 0, "connection closed");
                buf.extend_from_slice(&chunk[..n]);
            }
            return len;
        }
    }
}
