//! Proxies the mock plays: one listener (`--proxy-listen`) stands in for every
//! proxy; inside the rig each loopback address a client reaches it at is a proxy of its own, so
//! a log entry says which proxy carried what. The first byte tells the protocol: 4 is SOCKS4 (4a
//! when the address is 0.0.0.x), 5 SOCKS5 (no authentication or user name and password, RFC
//! 1929), anything else an HTTP proxy (absolute-form requests, and `CONNECT host:port`).
//!
//! It never forwards anything: every target is served by the mock itself, as if the client had
//! reached the target's host (plain HTTP, or TLS when the client's first byte opens a handshake).
//! A target that is no mock site gets the mock's 404. Each proxy can require credentials and can
//! fail on purpose (`PUT /__mock/proxies/<address>`); every connection or proxied request is
//! logged (`/__mock/proxylog`), the site requests it carried with `via` in `/__mock/log`.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use bytes::Bytes;
use hyper::body::Incoming;
use hyper::header::HeaderValue;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};

use crate::{MockBody, MockResponse, State, now_us, respond};

/// One proxy's settings, by the address it is reached at. Without any, an address is an open
/// proxy of every protocol.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyConfig {
    /// Credentials it requires: HTTP `Proxy-Authorization: Basic`, SOCKS5 user name and
    /// password, SOCKS4 the user id (the user name; no password exists there).
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    /// `hang`: accept and never answer; `close`: close at once; `refuse`: answer every request
    /// as refused (HTTP 502, SOCKS "connection refused" / "rejected").
    #[serde(default)]
    pub fault: Option<String>,
}

/// One connection to a proxy (a tunnel), or one request through an HTTP proxy.
#[derive(Clone, Debug, Serialize)]
pub struct ProxyEntry {
    pub seq: u64,
    /// The address the client reached the proxy at (`127.0.21.1:18200`).
    pub proxy: String,
    /// `http` (an absolute-form request), `connect`, `socks4`, `socks4a`, `socks5`.
    pub kind: String,
    /// `host:port` for tunnels; the request's method and URI for `http`.
    pub target: String,
    /// The credentials the client sent (HTTP: the decoded `Proxy-Authorization`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// SOCKS5: the methods the client offered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub methods: Option<Vec<u8>>,
    /// `ok`, `auth required` (HTTP 407 sent), `auth refused`, `refused`, or what was wrong.
    pub outcome: String,
    /// The tunnel carried TLS (the client's first byte opened a handshake).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<bool>,
    /// The mock connection number of the tunnel's inner connection, or of the HTTP proxy's.
    pub conn: u64,
    pub recv_us: u64,
}

impl State {
    fn proxy_config(&self, addr: &str) -> ProxyConfig {
        let ip = addr.rsplit_once(':').map_or(addr, |(ip, _)| ip);
        self.proxies.lock().unwrap().get(ip).cloned().unwrap_or_default()
    }

    fn push_proxy(&self, mut e: ProxyEntry) -> u64 {
        e.seq = self.proxy_seq.fetch_add(1, Ordering::Relaxed);
        let seq = e.seq;
        let mut log = self.proxy_log.lock().unwrap();
        if log.len() == crate::MAX_LOG_ENTRIES {
            log.pop_front();
        }
        log.push_back(e);
        seq
    }

    /// The `tls` of an entry already logged, once the tunnel's first byte is known.
    fn set_proxy_tls(&self, seq: u64, tls: bool) {
        if let Some(e) = self.proxy_log.lock().unwrap().iter_mut().rev().find(|e| e.seq == seq) {
            e.tls = Some(tls);
        }
    }
}

/// The proxy listener: every accepted connection is a proxy session at its local address.
pub async fn serve(listen: std::net::SocketAddr, state: Arc<State>) -> std::io::Result<()> {
    let listener = crate::listener(listen)?;
    eprintln!("dredgr-mock proxies listening on {}", listener.local_addr()?);
    loop {
        let (stream, _) = listener.accept().await?;
        let _ = stream.set_nodelay(true);
        let local = stream.local_addr().map(|a| a.to_string()).unwrap_or_default();
        tokio::spawn(session(state.clone(), stream, local));
    }
}

async fn session(state: Arc<State>, mut stream: tokio::net::TcpStream, proxy: String) {
    let cfg = state.proxy_config(&proxy);
    match cfg.fault.as_deref() {
        Some("hang") => {
            let _keep = &stream;
            std::future::pending::<()>().await
        }
        Some("close") => return,
        _ => {}
    }
    let mut first = [0u8; 1];
    match stream.peek(&mut first).await {
        Ok(1) => {}
        _ => return,
    }
    let entry = |kind: &str| ProxyEntry {
        seq: 0,
        proxy: proxy.clone(),
        kind: kind.into(),
        target: String::new(),
        username: None,
        password: None,
        methods: None,
        outcome: "ok".into(),
        tls: None,
        conn: 0,
        recv_us: now_us(),
    };
    match first[0] {
        4 => {
            let mut e = entry("socks4");
            match socks4(&mut stream, &cfg, &mut e).await {
                Ok(Some(host)) => tunnel_logged(state, stream, host, e).await,
                Ok(None) => {
                    state.push_proxy(e);
                }
                Err(err) => {
                    e.outcome = format!("broken: {err}");
                    state.push_proxy(e);
                }
            }
        }
        5 => {
            let mut e = entry("socks5");
            match socks5(&mut stream, &cfg, &mut e).await {
                Ok(Some(host)) => tunnel_logged(state, stream, host, e).await,
                Ok(None) => {
                    state.push_proxy(e);
                }
                Err(err) => {
                    e.outcome = format!("broken: {err}");
                    state.push_proxy(e);
                }
            }
        }
        _ => http_proxy(state, stream, proxy, cfg).await,
    }
}

async fn read_until_nul<S: AsyncRead + Unpin>(s: &mut S) -> std::io::Result<String> {
    let mut out = Vec::new();
    loop {
        let b = s.read_u8().await?;
        if b == 0 || out.len() > 1024 {
            return Ok(String::from_utf8_lossy(&out).into_owned());
        }
        out.push(b);
    }
}

/// A SOCKS4 or 4a request; the target host when granted.
async fn socks4(
    s: &mut tokio::net::TcpStream,
    cfg: &ProxyConfig,
    e: &mut ProxyEntry,
) -> std::io::Result<Option<String>> {
    let mut head = [0u8; 8];
    s.read_exact(&mut head).await?;
    let port = u16::from_be_bytes([head[2], head[3]]);
    let ip = std::net::Ipv4Addr::new(head[4], head[5], head[6], head[7]);
    let user = read_until_nul(s).await?;
    let host = if head[4..7] == [0, 0, 0] && head[7] != 0 {
        e.kind = "socks4a".into();
        read_until_nul(s).await?
    } else {
        ip.to_string()
    };
    e.target = format!("{host}:{port}");
    e.username = (!user.is_empty()).then_some(user.clone());
    let granted = if head[1] != 1 {
        e.outcome = format!("command {}", head[1]);
        false
    } else if cfg.fault.as_deref() == Some("refuse") {
        e.outcome = "refused".into();
        false
    } else if cfg.username.as_ref().is_some_and(|u| *u != user) {
        e.outcome = "auth refused".into();
        false
    } else {
        true
    };
    s.write_all(&[0, if granted { 0x5a } else { 0x5b }, 0, 0, 0, 0, 0, 0]).await?;
    Ok(granted.then_some(host))
}

/// A SOCKS5 greeting, sub-negotiation and request; the target host when granted.
async fn socks5(
    s: &mut tokio::net::TcpStream,
    cfg: &ProxyConfig,
    e: &mut ProxyEntry,
) -> std::io::Result<Option<String>> {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    let mut methods = vec![0u8; usize::from(head[1])];
    s.read_exact(&mut methods).await?;
    e.methods = Some(methods.clone());
    let needs_auth = cfg.username.is_some();
    let method = if needs_auth { 2 } else { 0 };
    if !methods.contains(&method) {
        s.write_all(&[5, 0xff]).await?;
        e.outcome = "no acceptable method".into();
        return Ok(None);
    }
    s.write_all(&[5, method]).await?;
    if needs_auth {
        let ver = s.read_u8().await?;
        let ulen = s.read_u8().await?;
        let mut user = vec![0u8; usize::from(ulen)];
        s.read_exact(&mut user).await?;
        let plen = s.read_u8().await?;
        let mut pass = vec![0u8; usize::from(plen)];
        s.read_exact(&mut pass).await?;
        let (user, pass) = (String::from_utf8_lossy(&user).into_owned(), String::from_utf8_lossy(&pass).into_owned());
        let ok =
            ver == 1 && cfg.username.as_deref() == Some(user.as_str()) && cfg.password.as_deref().unwrap_or("") == pass;
        e.username = Some(user);
        e.password = Some(pass);
        s.write_all(&[1, if ok { 0 } else { 1 }]).await?;
        if !ok {
            e.outcome = "auth refused".into();
            return Ok(None);
        }
    }
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let len = s.read_u8().await?;
            let mut name = vec![0u8; usize::from(len)];
            s.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            format!("[{}]", std::net::Ipv6Addr::from(a))
        }
        t => return Err(std::io::Error::other(format!("address type {t}"))),
    };
    let port = s.read_u16().await?;
    e.target = format!("{host}:{port}");
    if req[3] == 3 {
        e.target = format!("name {}", e.target);
    }
    let reply = if req[1] != 1 {
        e.outcome = format!("command {}", req[1]);
        7
    } else if cfg.fault.as_deref() == Some("refuse") {
        e.outcome = "refused".into();
        5
    } else {
        0
    };
    s.write_all(&[5, reply, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok((reply == 0).then_some(host.trim_start_matches('[').trim_end_matches(']').to_string()))
}

/// A granted tunnel: logged once its first byte says plain or TLS, then served as `host`.
async fn tunnel_logged<IO>(state: Arc<State>, io: IO, host: String, mut e: ProxyEntry)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    e.conn = state.connections.fetch_add(1, Ordering::Relaxed);
    let (conn, proxy) = (e.conn, e.proxy.clone());
    let seq = state.push_proxy(e);
    serve_tunnel(state, io, host, conn, seq, proxy.rsplit_once(':').map_or(proxy.as_str(), |(ip, _)| ip).into()).await;
}

async fn serve_tunnel<IO>(state: Arc<State>, mut io: IO, host: String, conn: u64, seq: u64, via: Arc<str>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut first = [0u8; 1];
    if !matches!(io.read(&mut first).await, Ok(1)) {
        return;
    }
    let tls = first[0] == 0x16;
    state.set_proxy_tls(seq, tls);
    let io = Prefixed { first: Some(first[0]), io };
    if tls {
        let Some(pki) = state.pki.get().cloned() else { return };
        crate::serve_tls_conn(state, pki, conn, io, host, true, Some(via)).await;
    } else {
        crate::serve_conn(state, conn, false, Some(via), io, None).await;
    }
}

/// An HTTP proxy session: absolute-form requests served by the mock, `CONNECT` tunnels.
async fn http_proxy(state: Arc<State>, stream: tokio::net::TcpStream, proxy: String, cfg: ProxyConfig) {
    let conn = state.connections.fetch_add(1, Ordering::Relaxed);
    let via: Arc<str> = proxy.rsplit_once(':').map_or(proxy.as_str(), |(ip, _)| ip).into();
    let cfg = Arc::new(cfg);
    let requests = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let service = hyper::service::service_fn(move |req: Request<Incoming>| {
        let (state, cfg, via, proxy) = (state.clone(), cfg.clone(), via.clone(), proxy.clone());
        let conn_req = requests.fetch_add(1, Ordering::Relaxed);
        async move {
            let connect = req.method() == Method::CONNECT;
            let mut e = ProxyEntry {
                seq: 0,
                proxy,
                kind: if connect { "connect" } else { "http" }.into(),
                target: if connect { req.uri().to_string() } else { format!("{} {}", req.method(), req.uri()) },
                username: None,
                password: None,
                methods: None,
                outcome: "ok".into(),
                tls: None,
                conn,
                recv_us: now_us(),
            };
            if let Some((user, pass)) =
                req.headers().get("proxy-authorization").and_then(|v| v.to_str().ok()).and_then(basic)
            {
                e.username = Some(user);
                e.password = Some(pass);
            }
            if let Some(user) = &cfg.username
                && (e.username.as_ref() != Some(user)
                    || e.password.as_deref().unwrap_or("") != cfg.password.as_deref().unwrap_or(""))
            {
                e.outcome = if e.username.is_some() { "auth refused" } else { "auth required" }.into();
                state.push_proxy(e);
                let mut resp =
                    respond(StatusCode::PROXY_AUTHENTICATION_REQUIRED, "text/plain", "proxy authentication required");
                resp.headers_mut()
                    .insert("proxy-authenticate", HeaderValue::from_static("Basic realm=\"dredgr-mock\""));
                return Ok::<MockResponse, std::io::Error>(resp);
            }
            if cfg.fault.as_deref() == Some("refuse") {
                e.outcome = "refused".into();
                state.push_proxy(e);
                return Ok(respond(StatusCode::BAD_GATEWAY, "text/plain", "proxy: connection refused"));
            }
            if connect {
                let Some(host) =
                    req.uri().authority().map(|a| a.host().trim_start_matches('[').trim_end_matches(']').to_string())
                else {
                    e.outcome = "CONNECT without host:port".into();
                    state.push_proxy(e);
                    return Ok(respond(StatusCode::BAD_REQUEST, "text/plain", "CONNECT needs host:port"));
                };
                e.conn = state.connections.fetch_add(1, Ordering::Relaxed);
                let inner = e.conn;
                let seq = state.push_proxy(e);
                tokio::spawn(async move {
                    let Ok(upgraded) = hyper::upgrade::on(req).await else { return };
                    serve_tunnel(state, hyper_util::rt::TokioIo::new(upgraded), host, inner, seq, via).await;
                });
                let mut resp = Response::new(MockBody::full(Bytes::new()));
                *resp.status_mut() = StatusCode::OK;
                return Ok(resp);
            }
            state.push_proxy(e);
            crate::handle(state, conn, conn_req, false, Some(via), req).await
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}

/// `Basic <base64(user:pass)>` decoded.
fn basic(v: &str) -> Option<(String, String)> {
    let b64 = v.strip_prefix("Basic ").or_else(|| v.strip_prefix("basic "))?.trim();
    let raw = base64_decode(b64)?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (u, p) = text.split_once(':')?;
    Some((u.to_string(), p.to_string()))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let s = s.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// A stream with one byte already read put back in front.
struct Prefixed<IO> {
    first: Option<u8>,
    io: IO,
}

impl<IO: AsyncRead + Unpin> AsyncRead for Prefixed<IO> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if let Some(b) = self.first.take() {
            buf.put_slice(&[b]);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<IO: AsyncWrite + Unpin> AsyncWrite for Prefixed<IO> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_credentials_decode() {
        // "user:pa ss" and "a:" (an empty password).
        assert_eq!(basic("Basic dXNlcjpwYSBzcw=="), Some(("user".into(), "pa ss".into())));
        assert_eq!(basic("Basic YTo="), Some(("a".into(), String::new())));
        assert_eq!(basic("Bearer x"), None);
    }

    async fn mock_with_site() -> (Arc<State>, std::net::SocketAddr) {
        let state = Arc::new(State::default());
        state.sites.lock().unwrap().insert(
            "j1".into(),
            serde_json::from_value(serde_json::json!({"kind": "json", "total": 1})).expect("site"),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let s = state.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.expect("accept");
                let local = stream.local_addr().expect("local").to_string();
                tokio::spawn(session(s.clone(), stream, local));
            }
        });
        (state, addr)
    }

    async fn answer(s: &mut tokio::net::TcpStream) -> String {
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out).await;
        String::from_utf8_lossy(&out).into_owned()
    }

    /// SOCKS5 with user name and password, a domain target: the site's page through it, the
    /// request logged with `via` and the session with its credentials.
    #[tokio::test]
    async fn socks5_with_credentials_reaches_a_site() {
        let (state, addr) = mock_with_site().await;
        state.proxies.lock().unwrap().insert(
            "127.0.0.1".into(),
            ProxyConfig { username: Some("u".into()), password: Some("p".into()), fault: None },
        );
        let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
        s.write_all(&[5, 2, 0, 2]).await.expect("greeting");
        let mut r = [0u8; 2];
        s.read_exact(&mut r).await.expect("method");
        assert_eq!(r, [5, 2]);
        s.write_all(&[1, 1, b'u', 1, b'p']).await.expect("auth");
        s.read_exact(&mut r).await.expect("auth reply");
        assert_eq!(r, [1, 0]);
        let mut req = vec![5, 1, 0, 3, 9];
        req.extend_from_slice(b"site.test");
        req.extend_from_slice(&80u16.to_be_bytes());
        s.write_all(&req).await.expect("request");
        let mut rep = [0u8; 10];
        s.read_exact(&mut rep).await.expect("reply");
        assert_eq!(rep[1], 0);
        s.write_all(b"GET /site/j1/ HTTP/1.1\r\nHost: site.test\r\nConnection: close\r\n\r\n").await.expect("get");
        assert!(answer(&mut s).await.starts_with("HTTP/1.1 200"));
        let p = state.proxy_log.lock().unwrap().back().cloned().expect("logged");
        assert_eq!(
            (p.kind.as_str(), p.target.as_str(), p.username.as_deref(), p.outcome.as_str(), p.tls),
            ("socks5", "name site.test:80", Some("u"), "ok", Some(false))
        );
        assert_eq!(state.log.lock().unwrap().back().and_then(|e| e.via.clone()).as_deref(), Some("127.0.0.1"));
    }

    /// SOCKS4 with a user id it does not know: rejected (0x5b), nothing served.
    #[tokio::test]
    async fn socks4_wrong_user_is_rejected() {
        let (state, addr) = mock_with_site().await;
        state
            .proxies
            .lock()
            .unwrap()
            .insert("127.0.0.1".into(), ProxyConfig { username: Some("u".into()), password: None, fault: None });
        let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
        s.write_all(&[4, 1, 0, 80, 127, 0, 0, 1, b'x', 0]).await.expect("request");
        let mut rep = [0u8; 8];
        s.read_exact(&mut rep).await.expect("reply");
        assert_eq!(rep[1], 0x5b);
        let p = state.proxy_log.lock().unwrap().back().cloned().expect("logged");
        assert_eq!(
            (p.kind.as_str(), p.target.as_str(), p.outcome.as_str()),
            ("socks4", "127.0.0.1:80", "auth refused")
        );
    }

    /// An HTTP proxy with credentials: 407 without them, the page with them (absolute form).
    #[tokio::test]
    async fn http_proxy_asks_for_credentials() {
        let (state, addr) = mock_with_site().await;
        state.proxies.lock().unwrap().insert(
            "127.0.0.1".into(),
            ProxyConfig { username: Some("u".into()), password: Some("p".into()), fault: None },
        );
        let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
        s.write_all(b"GET http://site.test/site/j1/ HTTP/1.1\r\nHost: site.test\r\nConnection: close\r\n\r\n")
            .await
            .expect("get");
        let a = answer(&mut s).await;
        assert!(a.starts_with("HTTP/1.1 407") && a.to_ascii_lowercase().contains("proxy-authenticate: basic"), "{a}");
        let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
        // u:p
        s.write_all(b"GET http://site.test/site/j1/ HTTP/1.1\r\nHost: site.test\r\nProxy-Authorization: Basic dTpw\r\nConnection: close\r\n\r\n").await.expect("get");
        assert!(answer(&mut s).await.starts_with("HTTP/1.1 200"));
        let log = state.proxy_log.lock().unwrap();
        let outcomes: Vec<&str> = log.iter().map(|e| e.outcome.as_str()).collect();
        assert_eq!(outcomes, ["auth required", "ok"]);
        assert_eq!(log[1].target, "GET http://site.test/site/j1/");
    }
}
