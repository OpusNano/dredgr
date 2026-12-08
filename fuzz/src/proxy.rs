//! dredgr's proxy handshakes (`proxy.rs`: HTTP `CONNECT`, SOCKS4, SOCKS5 with and without
//! credentials) against references written from the protocols, over a scripted proxy that
//! answers with the input: the same verdict (a tunnel, a refusing proxy, a refused site or a
//! broken connection), and on a tunnel nothing read past the proxy's answer. The input's first
//! byte picks the protocol, the credentials and the site's host, the second the size of the
//! pieces the answer comes in, the rest is the proxy's answer, after which it closes.

use std::pin::Pin;
use std::task::{Context, Poll};

use dredgr_server::proxy::{Kind, Proxy, tunnel};
use dredgr_server::transport::TransportError;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The longest `CONNECT` answer head dredgr reads, and the most it reads at once.
const MAX_CONNECT_HEAD: usize = 16 * 1024;
const CONNECT_CHUNK: usize = 1024;

#[derive(Debug, PartialEq)]
enum Verdict {
    /// A tunnel, with this many bytes of the answer read.
    Open(usize),
    /// The proxy refused or does not speak the protocol.
    Proxy,
    /// The proxy refused the site.
    Unreached,
    /// The connection ended early.
    Broken,
}

/// A proxy that answers with `answer`, `piece` bytes a read at most, then closes; it takes
/// whatever is written.
struct Scripted<'a> {
    answer: &'a [u8],
    read: usize,
    piece: usize,
}

impl AsyncRead for Scripted<'_> {
    fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let n = self.piece.min(buf.remaining()).min(self.answer.len() - self.read);
        buf.put_slice(&self.answer[self.read..self.read + n]);
        self.read += n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Scripted<'_> {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

thread_local! {
    static RUNTIME: tokio::runtime::Runtime =
        tokio::runtime::Builder::new_current_thread().build().expect("a runtime");
}

/// Panics when dredgr's verdict differs from the reference's.
pub fn check(input: &[u8]) {
    let Some((&[pick, size], answer)) = input.split_first_chunk::<2>() else { return };
    let kind = [Kind::Http, Kind::Socks4, Kind::Socks5][usize::from(pick % 3)];
    let credentials = pick & 4 != 0;
    let host = if kind == Kind::Socks4 {
        "127.0.0.1"
    } else {
        ["site.example", "127.0.0.1", "::1"][usize::from(pick >> 3) % 3]
    };
    let proxy = Proxy {
        kind,
        host: "127.0.0.3".into(),
        port: 1080,
        username: if credentials { "user".into() } else { String::new() },
        password: if credentials && kind != Kind::Socks4 { "pass".into() } else { String::new() },
    };
    let piece = 1 << (size % 14);
    let mut stream = Scripted { answer, read: 0, piece };
    let got = match RUNTIME.with(|rt| rt.block_on(tunnel(&mut stream, &proxy, host, 443))) {
        Ok(_) => Verdict::Open(stream.read),
        Err(TransportError::Proxy(_)) => Verdict::Proxy,
        Err(TransportError::Unreached(_)) => Verdict::Unreached,
        Err(TransportError::Connection(_)) => Verdict::Broken,
        Err(e) => panic!("{kind:?}: an error no handshake gives: {e:?}"),
    };
    let want = match kind {
        Kind::Http => connect(answer, piece),
        Kind::Socks4 => socks4(answer),
        Kind::Socks5 => socks5(answer, credentials),
    };
    assert_eq!(
        got,
        want,
        "{kind:?}, credentials {credentials}, pieces of {piece}, answer {:?}",
        answer.escape_ascii().to_string()
    );
}

/// An HTTP proxy's answer to `CONNECT`, read `piece` bytes at a time (at most a chunk) until its
/// head ends: a tunnel on a 2xx with nothing after the head in what was read.
fn connect(answer: &[u8], piece: usize) -> Verdict {
    let step = piece.min(CONNECT_CHUNK);
    let mut got = 0;
    let end = loop {
        if got == answer.len() {
            return Verdict::Broken;
        }
        got = (got + step).min(answer.len());
        if let Some(i) = answer[..got].windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if got > MAX_CONNECT_HEAD {
            return Verdict::Proxy;
        }
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut head = httparse::Response::new(&mut headers);
    let Ok(httparse::Status::Complete(_)) = head.parse(&answer[..end]) else { return Verdict::Proxy };
    match head.code.expect("a complete head's code") {
        200..=299 if end == got => Verdict::Open(end),
        200..=299 | 407 => Verdict::Proxy,
        _ => Verdict::Unreached,
    }
}

/// A SOCKS4 reply: eight bytes, the second 0x5A for granted, 0x5C or 0x5D for a refused user id.
fn socks4(answer: &[u8]) -> Verdict {
    match answer.get(..8) {
        None => Verdict::Broken,
        Some([_, 0x5A, ..]) => Verdict::Open(8),
        Some([_, 0x5C | 0x5D, ..]) => Verdict::Proxy,
        Some(_) => Verdict::Unreached,
    }
}

/// SOCKS5 (RFC 1928): the method chosen (no authentication, or user name and password of RFC
/// 1929 when offered, with its status), then the reply to the connect request and the bound
/// address of the type it gives.
fn socks5(answer: &[u8], credentials: bool) -> Verdict {
    let Some(&[version, method]) = answer.get(..2) else { return Verdict::Broken };
    if version != 5 {
        return Verdict::Proxy;
    }
    let mut at = 2;
    match method {
        0 => {}
        2 if credentials => {
            let Some(&[_, status]) = answer.get(2..4) else { return Verdict::Broken };
            if status != 0 {
                return Verdict::Proxy;
            }
            at = 4;
        }
        _ => return Verdict::Proxy,
    }
    let Some(&[_, reply, _, address]) = answer.get(at..at + 4) else { return Verdict::Broken };
    if reply != 0 {
        return Verdict::Unreached;
    }
    at += 4;
    let len = match address {
        1 => 4,
        4 => 16,
        3 => {
            let Some(&n) = answer.get(at) else { return Verdict::Broken };
            at += 1;
            usize::from(n)
        }
        _ => return Verdict::Proxy,
    };
    let end = at + len + 2;
    if end > answer.len() { Verdict::Broken } else { Verdict::Open(end) }
}
