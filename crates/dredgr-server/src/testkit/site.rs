//! A scripted HTTP/1.1 site for tests: each request is read whole (head, then the body by its
//! `content-length`) and handed to a function that returns the exact bytes to send.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// One request as the site sees it: the head (request line and headers, with the blank line that
/// ends it) and the body read by its `content-length`.
pub struct Request {
    pub head: String,
    pub body: Vec<u8>,
    /// The site's own address.
    pub addr: SocketAddr,
}

impl Request {
    pub fn method(&self) -> &str {
        self.head.split(' ').next().unwrap_or("")
    }

    pub fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or("")
    }

    /// The first header named `name` (any case), its value trimmed.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head
            .lines()
            .skip(1)
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
    }
}

/// A complete answer: status line, `content-length`, the extra `headers`, the body.
pub fn reply<K: AsRef<str>, V: AsRef<str>>(
    status: u16,
    headers: impl IntoIterator<Item = (K, V)>,
    body: impl AsRef<[u8]>,
) -> Vec<u8> {
    let body = body.as_ref();
    let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{}: {}\r\n", k.as_ref(), v.as_ref()));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

/// `reply` with no extra headers.
pub fn plain(status: u16, body: impl AsRef<[u8]>) -> Vec<u8> {
    reply(status, std::iter::empty::<(&str, &str)>(), body)
}

/// How a site binds and treats its connections.
#[derive(Clone, Copy)]
pub struct Options {
    /// The loopback address to listen on, on a free port.
    pub ip: [u8; 4],
    /// When the answer is None: keep the connection open and silent instead of closing it.
    pub hang: bool,
    /// Close the connection after each answer instead of reading the next request on it.
    pub close: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { ip: [127, 0, 0, 1], hang: false, close: false }
    }
}

/// A running site: its address and the number of connections it has accepted.
pub struct Site {
    pub addr: SocketAddr,
    pub connections: Arc<AtomicUsize>,
}

/// A site with connections kept alive: each request is given to `answer`, which returns the bytes
/// to send. None closes the connection, or keeps it silent when `hang`.
pub async fn serve(hang: bool, answer: impl Fn(&Request) -> Option<Vec<u8>> + Send + Sync + 'static) -> SocketAddr {
    serve_with(Options { hang, ..Options::default() }, answer).await.addr
}

/// `serve` with the given options. The site runs until the test's runtime ends.
pub async fn serve_with(
    options: Options,
    answer: impl Fn(&Request) -> Option<Vec<u8>> + Send + Sync + 'static,
) -> Site {
    serve_after(options, move |r| answer(r).map(|bytes| (Duration::ZERO, bytes))).await
}

/// `serve_with` where each answer is sent after the delay it comes with.
pub async fn serve_after(
    options: Options,
    answer: impl Fn(&Request) -> Option<(Duration, Vec<u8>)> + Send + Sync + 'static,
) -> Site {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::from(options.ip), 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (answer, connections) = (Arc::new(answer), Arc::new(AtomicUsize::new(0)));
    let counted = Arc::clone(&connections);
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let answer = Arc::clone(&answer);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let mut request = Request { head, body: Vec::new(), addr };
                    let len: usize = request.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                    while buf.len() < end + len {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    request.body = buf.drain(..end + len).skip(end).collect();
                    let Some((delay, out)) = answer(&request) else {
                        if options.hang {
                            std::future::pending::<()>().await;
                        }
                        return;
                    };
                    tokio::time::sleep(delay).await;
                    if s.write_all(&out).await.is_err() || options.close {
                        return;
                    }
                }
            });
        }
    });
    Site { addr, connections }
}
