//! dredgr's HTTP/1 answer reading (`dredgr_server::h1`) against hyper's client, both over the
//! same in-memory site: the same status, headers and body and the same verdict on whether the
//! connection can carry another request, or both refuse the answer the same way.
//!
//! The input's first byte says how the site sends the rest of the input, the answer: its lowest
//! bit whether the site closes the connection after it (1) or holds it open (0), the other bits
//! the size of the pieces it arrives in (0: all at once). A site that holds the connection open
//! never sends more, so a reader waiting for more stalls.
//!
//! Where they differ by design: a body announced over dredgr's limit is refused unread, and a
//! head that has gone wrong is refused at once, where hyper waits for the head's end first.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::{pending, poll_fn};
use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dredgr_server::h1::{self, Source, Stall};
use dredgr_server::transport::{MAX_BODY, TransportError};

/// How long a body may go without a byte, and how long a whole exchange may take. The clock is
/// paused: a stalled reader's timer fires as soon as nothing else can run.
const STALL: Duration = Duration::from_secs(5);
const EXCHANGE: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Answer { status: u16, headers: Vec<(String, String)>, body: Vec<u8>, reused: bool },
    Broken,
    TooLarge,
    Stall,
}

/// The site's side of one connection: the answer's pieces not read yet.
struct Site {
    pieces: VecDeque<Vec<u8>>,
    close: bool,
}

impl Site {
    fn new(answer: &[u8], size: usize, close: bool) -> Self {
        let pieces = match size {
            _ if answer.is_empty() => VecDeque::new(),
            0 => VecDeque::from([answer.to_vec()]),
            n => answer.chunks(n).map(<[u8]>::to_vec).collect(),
        };
        Site { pieces, close }
    }

    /// At most `max` bytes of the next piece; `None` once every piece was read.
    fn take(&mut self, max: usize) -> Option<Vec<u8>> {
        let front = self.pieces.front_mut()?;
        if front.len() <= max {
            return self.pieces.pop_front();
        }
        let rest = front.split_off(max);
        Some(std::mem::replace(front, rest))
    }

    /// Whether the connection could carry another request now: open, nothing left unread.
    fn idle(&self) -> bool {
        !self.close && self.pieces.is_empty()
    }
}

impl Source for Site {
    async fn read_some(
        &mut self,
        buf: &mut Vec<u8>,
        limit: usize,
        _stall: Option<&mut Stall<'_>>,
    ) -> Result<usize, TransportError> {
        match self.take(limit) {
            Some(bytes) => {
                buf.extend_from_slice(&bytes);
                Ok(bytes.len())
            }
            None if self.close => Ok(0),
            None => pending().await,
        }
    }
}

/// The site as hyper's connection: it answers once the whole request head was written to it
/// (hyper reads an idle connection, and takes bytes there as an unasked answer).
struct Io {
    site: Site,
    request: Vec<u8>,
    reader: Option<Waker>,
}

impl hyper::rt::Read for Io {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.request.ends_with(b"\r\n\r\n") {
            self.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        match self.site.take(buf.remaining()) {
            Some(bytes) => buf.put_slice(&bytes),
            None if self.site.close => {}
            None => return Poll::Pending,
        }
        Poll::Ready(Ok(()))
    }
}

impl hyper::rt::Write for Io {
    fn poll_write(mut self: Pin<&mut Self>, _cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.request.extend_from_slice(buf);
        if let Some(w) = self.reader.take() {
            w.wake();
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn kind(e: &TransportError) -> Outcome {
    match e {
        TransportError::Connection(_) => Outcome::Broken,
        TransportError::TooLarge => Outcome::TooLarge,
        TransportError::Timeout(_) => Outcome::Stall,
        e => panic!("h1 failed as it never should: {e}"),
    }
}

async fn via_h1(mut site: Site) -> Outcome {
    let mut buf = Vec::new();
    let head = match h1::read_head(&mut site, &mut buf).await {
        Ok(h) => h,
        Err(e) => return kind(&e),
    };
    match h1::read_body(&mut site, &head, &mut buf, STALL).await {
        Err(e) => kind(&e),
        Ok((body, clean)) => {
            let reused = head.keep_alive && clean && site.idle();
            Outcome::Answer { status: head.status, headers: head.headers, body, reused }
        }
    }
}

async fn via_hyper(site: Site) -> Outcome {
    use http_body_util::{BodyExt as _, Empty};
    let (mut sender, mut conn) = hyper::client::conn::http1::Builder::new()
        .handshake::<_, Empty<bytes::Bytes>>(Io { site, request: Vec::new(), reader: None })
        .await
        .expect("handshake");
    let req = hyper::Request::get("/x").header(hyper::header::HOST, "site.test").body(Empty::new()).expect("request");
    let exchange = async {
        let resp = sender.send_request(req).await.map_err(|_| Outcome::Broken)?;
        let status = resp.status().as_u16();
        let says = |word: &str| {
            resp.headers()
                .get_all(hyper::header::CONNECTION)
                .iter()
                .any(|v| v.to_str().is_ok_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(word))))
        };
        // After a 101 hyper hands the connection over for the upgrade: never another request.
        let keep = status != 101
            && match resp.version() {
                hyper::Version::HTTP_11 => !says("close"),
                hyper::Version::HTTP_10 => says("keep-alive"),
                _ => false,
            };
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        let mut body = resp.into_body();
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(d) = frame.map_err(|_| Outcome::Broken)?.into_data() {
                out.extend_from_slice(&d);
                if out.len() > MAX_BODY {
                    return Err(Outcome::TooLarge);
                }
            }
        }
        drop(sender);
        Ok((status, headers, out, keep))
    };
    let mut exchange = pin!(tokio::time::timeout(EXCHANGE, exchange));
    let mut conn_done: Option<hyper::Result<()>> = None;
    let out = poll_fn(|cx| {
        if conn_done.is_none()
            && let Poll::Ready(r) = conn.poll_without_shutdown(cx)
        {
            conn_done = Some(r);
        }
        exchange.as_mut().poll(cx)
    })
    .await;
    let (status, headers, body, keep) = match out {
        Err(_) => return Outcome::Stall,
        Ok(Err(o)) => return o,
        Ok(Ok(x)) => x,
    };
    let mut reused = false;
    if keep {
        let finished = match conn_done {
            Some(r) => r.is_ok(),
            None => matches!(
                tokio::time::timeout(Duration::from_secs(1), poll_fn(|cx| conn.poll_without_shutdown(cx))).await,
                Ok(Ok(()))
            ),
        };
        if finished {
            let parts = conn.into_parts();
            reused = parts.read_buf.is_empty() && parts.io.site.idle();
        }
    }
    Outcome::Answer { status, headers, body, reused }
}

/// Whether hyper's client refuses the answer's head (or the site closes before one came).
async fn hyper_refuses_head(site: Site) -> bool {
    use http_body_util::Empty;
    let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
        .handshake::<_, Empty<bytes::Bytes>>(Io { site, request: Vec::new(), reader: None })
        .await
        .expect("handshake");
    let req = hyper::Request::get("/x").header(hyper::header::HOST, "site.test").body(Empty::new()).expect("request");
    let mut conn = pin!(conn);
    let mut asked = pin!(sender.send_request(req));
    let mut conn_done = false;
    let answer = poll_fn(|cx| {
        conn_done = conn_done || conn.as_mut().poll(cx).is_ready();
        asked.as_mut().poll(cx)
    });
    tokio::time::timeout(EXCHANGE, answer).await.expect("the site closes").is_err()
}

thread_local! {
    static RUNTIME: RefCell<tokio::runtime::Runtime> = RefCell::new(
        tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().expect("runtime"),
    );
}

/// Panics when `h1` reads the answer otherwise than hyper's client.
pub fn check(input: &[u8]) {
    let Some((&how, answer)) = input.split_first() else { return };
    let (close, size) = (how & 1 == 1, usize::from(how >> 1));
    let (got, want) = RUNTIME.with_borrow(|rt| {
        rt.block_on(async {
            let got = tokio::time::timeout(EXCHANGE, via_h1(Site::new(answer, size, close))).await;
            (got.unwrap_or(Outcome::Stall), via_hyper(Site::new(answer, size, close)).await)
        })
    });
    match (&got, &want) {
        // A body announced over the limit is refused before it is read; hyper reads what came.
        (Outcome::TooLarge, Outcome::Broken | Outcome::Stall) => {}
        // A head that cannot be valid however it goes on is refused at once, not after a stall;
        // hyper parses a partial head again only once the head's end has come, and must refuse
        // it then.
        (Outcome::Broken, Outcome::Stall) if !close => {
            let mut ended = Site::new(answer, size, true);
            ended.pieces.push_back(b"\r\n\r\n".to_vec());
            let refused = RUNTIME.with_borrow(|rt| rt.block_on(hyper_refuses_head(ended)));
            assert!(refused, "h1 refused an answer whose head hyper reads once it ends");
        }
        _ => assert_eq!(got, want, "h1 (left) and hyper (right) differ"),
    }
}
