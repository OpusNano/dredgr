//! One HTTP/1.1 exchange with a site on a connection the transport holds.
//!
//! The request is written in one piece, the answer's head is parsed by `httparse` (the parser
//! hyper uses, with hyper's defaults: 100 headers, a head of at most [`MAX_HEAD`] bytes, no
//! relaxations), and the body is read straight into the buffer the engine gets: a
//! `Content-Length` body into one allocation of that size, not copied again. One stall timer per
//! body, moved only when it fires.
//!
//! What the answer must look like is hyper 1.x's client rule (RFC 9112 section 6.3):
//! informational answers other than 101 are skipped; 101, 204 and 304 have no body;
//! `Transfer-Encoding` decides when present (chunked when its last coding is `chunked`,
//! otherwise read to the close; an error on HTTP/1.0); else `Content-Length`, whose values must
//! all agree; else the body runs to the close. Chunked framing is checked byte for byte as hyper
//! checks it (a size digit first, hex sizes that must not overflow, at most 16 kB of extensions
//! per body, CRLF after each chunk, at most 100 trailer lines in 16 kB, trailers that parse as
//! headers). Anything else is a broken answer ([`TransportError::Connection`]), retried like a
//! broken connection.

use std::future::poll_fn;
use std::io;
use std::pin::{Pin, pin};
use std::task::Poll;
use std::time::Duration;

use bytes::BufMut as _;
use tokio::net::TcpStream;
use tokio::time::{Instant, Sleep};

use crate::transport::{Cut, MAX_BODY, TransportError};

/// hyper's largest head (its default read buffer limit).
pub const MAX_HEAD: usize = 8192 + 4096 * 100;
/// hyper's default for headers in a head and lines in chunked trailers.
const MAX_HEADERS: usize = 100;
/// hyper's limit on chunk extension bytes over a body, and on trailer bytes.
const EXTENSIONS_LIMIT: u64 = 16 * 1024;
const TRAILER_LIMIT: usize = 16 * 1024;
/// First read for a head (hyper's first read is the same size).
const HEAD_READ: usize = 8192;

/// A parsed answer head.
pub struct Head {
    pub status: u16,
    /// Lower-case names, values as sent; one name's values together, names in the order they
    /// first appear (the order of hyper's header map).
    pub headers: Vec<(String, String)>,
    /// The site lets the connection carry another request.
    pub keep_alive: bool,
    framing: Framing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Empty,
    Length(u64),
    Chunked,
    Close,
}

fn broken(why: impl Into<String>) -> TransportError {
    TransportError::Connection(why.into())
}

fn io_broken(e: io::Error) -> TransportError {
    TransportError::Connection(e.to_string())
}

/// A connection to a site: a plain socket, or TLS on one. Both are driven in the
/// search's own task: no connection task, no copy through a stream adapter.
pub enum Conn {
    Plain(TcpStream),
    Tls(Box<Tls>),
}

/// rustls's state on the socket it runs over.
pub struct Tls {
    pub tcp: TcpStream,
    pub tls: rustls::ClientConnection,
    /// Records read from the socket that rustls has not taken yet: rustls takes at most 4 kB a
    /// call, a socket read takes up to [`TLS_RECV`].
    /// Its memory is released once rustls has taken it all, so an idle connection holds none.
    inbox: Vec<u8>,
    /// How much of `inbox` rustls has taken.
    taken: usize,
    /// Plaintext rustls holds, as its last processing said, less what was read since.
    plain: usize,
    /// Made without checking the site's certificate (the validation setting exempted it).
    unchecked: bool,
}

impl Conn {
    /// The socket under the connection.
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Conn::Plain(s) => s,
            Conn::Tls(t) => &t.tcp,
        }
    }

    /// Whether the site's certificate was not checked when the connection was made.
    pub fn unchecked(&self) -> bool {
        matches!(self, Conn::Tls(t) if t.unchecked)
    }

    /// Nothing is left unread in the connection's own buffers (TLS: plaintext decrypted beyond
    /// the answer, or the site's close), so that it can carry another request.
    pub fn nothing_buffered(&mut self) -> bool {
        match self {
            Conn::Plain(_) => true,
            Conn::Tls(t) => {
                use io::Read as _;
                // Records already read but not yet taken (a late session ticket, say) first.
                while t.taken < t.inbox.len() {
                    if !matches!(take_records(t), Ok(Some(1..))) {
                        return false;
                    }
                }
                matches!(t.tls.reader().read(&mut [0u8; 1]), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
            }
        }
    }
}

/// The socket as `io::Read` and `io::Write` for rustls: reads and writes that never wait
/// (`WouldBlock` instead).
struct Sock<'a>(&'a TcpStream);

impl io::Read for Sock<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.try_read(b)
    }
}

impl io::Write for Sock<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.try_write(b)
    }
    /// All queued records in one write: rustls hands each record as its own slice, and the
    /// default would send one per call.
    fn write_vectored(&mut self, bufs: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.0.try_write_vectored(bufs)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A TLS failure the site (or its certificate) caused: not a broken connection, so not retried.
fn tls_failed(e: rustls::Error) -> TransportError {
    TransportError::Tls(e.to_string())
}

/// Send what rustls has to send.
async fn flush_tls(t: &mut Tls) -> Result<(), TransportError> {
    while t.tls.wants_write() {
        match t.tls.write_tls(&mut Sock(&t.tcp)) {
            Ok(0) => return Err(broken("the connection closed while the request was written")),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => t.tcp.writable().await.map_err(io_broken)?,
            Err(e) => return Err(io_broken(e)),
        }
    }
    Ok(())
}

/// The most one socket read takes for rustls.
const TLS_RECV: usize = 64 * 1024;

/// Hand rustls the next TLS records and process them: how many bytes it took (0: the end of the
/// stream, which rustls notes so that its reader says how the stream ended), `None` if the
/// socket would block. Records come from `inbox`, filled by one socket read when empty.
fn take_records(t: &mut Tls) -> Result<Option<usize>, TransportError> {
    if t.taken == t.inbox.len() {
        t.inbox.clear();
        t.taken = 0;
        t.inbox.reserve_exact(TLS_RECV);
        match t.tcp.try_read_buf(&mut (&mut t.inbox).limit(TLS_RECV)) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                t.inbox = Vec::new();
                return Ok(None);
            }
            Err(e) => return Err(io_broken(e)),
        }
    }
    // An empty inbox here is the end of the stream: rustls reads 0 bytes and notes it.
    let n = t.tls.read_tls(&mut &t.inbox[t.taken..]).map_err(io_broken)?;
    t.taken += n;
    if t.taken == t.inbox.len() {
        t.inbox = Vec::new();
        t.taken = 0;
    }
    match t.tls.process_new_packets() {
        Ok(state) => t.plain = state.plaintext_bytes_to_read(),
        Err(e) => {
            // rustls queued the alert that says why (a certificate it refused: `bad_certificate`,
            // `unknown_ca`); written without waiting, as the connection is dropped next.
            while t.tls.wants_write() && matches!(t.tls.write_tls(&mut Sock(&t.tcp)), Ok(1..)) {}
            return Err(tls_failed(e));
        }
    }
    Ok(Some(n))
}

/// The TLS handshake on a new socket, as the client for `name`. It ends with the client's last
/// flight (TLS 1.3: its Finished) still queued: `write_all` sends it with the request, in one
/// write.
pub async fn handshake(
    tcp: TcpStream,
    config: std::sync::Arc<rustls::ClientConfig>,
    name: rustls::pki_types::ServerName<'static>,
    unchecked: bool,
) -> Result<Conn, TransportError> {
    let tls = rustls::ClientConnection::new(config, name).map_err(tls_failed)?;
    let mut t = Box::new(Tls { tcp, tls, inbox: Vec::new(), taken: 0, plain: 0, unchecked });
    loop {
        if !t.tls.is_handshaking() {
            return Ok(Conn::Tls(t));
        }
        flush_tls(&mut t).await?;
        match take_records(&mut t)? {
            None => t.tcp.readable().await.map_err(io_broken)?,
            Some(0) => return Err(broken("the site closed the connection during the TLS handshake")),
            Some(_) => {}
        }
    }
}

pub async fn write_all(conn: &mut Conn, mut bytes: &[u8]) -> Result<(), TransportError> {
    match conn {
        Conn::Plain(stream) => {
            while !bytes.is_empty() {
                match stream.try_write(bytes) {
                    Ok(0) => return Err(broken("the connection closed while the request was written")),
                    Ok(n) => bytes = &bytes[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => stream.writable().await.map_err(io_broken)?,
                    Err(e) => return Err(io_broken(e)),
                }
            }
        }
        Conn::Tls(t) => {
            use io::Write as _;
            while !bytes.is_empty() {
                let n = t.tls.writer().write(bytes).map_err(io_broken)?;
                bytes = &bytes[n..];
                flush_tls(t).await?;
            }
        }
    }
    Ok(())
}

/// Most plaintext taken from rustls in one read: a TLS record's (the spare room it is read
/// into is zeroed first).
const TLS_READ: usize = 16 * 1024;

/// Where an answer's bytes come from: a connection to a site ([`Conn`]), or anything else that
/// serves bytes in pieces, so that the framing can be tested without a socket.
pub trait Source {
    /// Read once, appending at most `limit` bytes (`limit` > 0) to `buf`, waiting as long as
    /// needed; with `stall`, fail with [`TransportError::Timeout`] once no byte has come for that
    /// long. Returns 0 at the end of the stream.
    fn read_some(
        &mut self,
        buf: &mut Vec<u8>,
        limit: usize,
        stall: Option<&mut Stall<'_>>,
    ) -> impl Future<Output = Result<usize, TransportError>> + Send;
}

/// The end of the stream: TLS also when the site closed the socket without saying so first, as
/// .NET's reader and most clients take it (a body whose length was announced still fails short).
impl Source for Conn {
    async fn read_some(
        &mut self,
        buf: &mut Vec<u8>,
        limit: usize,
        mut stall: Option<&mut Stall<'_>>,
    ) -> Result<usize, TransportError> {
        match self {
            Conn::Plain(stream) => loop {
                match stream.try_read_buf(&mut (&mut *buf).limit(limit)) {
                    Ok(n) => {
                        if let Some(s) = stall {
                            s.last = Instant::now();
                        }
                        return Ok(n);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(io_broken(e)),
                }
                wait_readable(stream, stall.as_deref_mut()).await?;
            },
            Conn::Tls(t) => {
                let mut ended = false;
                loop {
                    use io::Read as _;
                    let at = buf.len();
                    // Room for what rustls holds (zeroed first): one byte when it holds none, to learn
                    // whether the stream ended.
                    buf.resize(at + limit.min(TLS_READ).min(t.plain.max(1)), 0);
                    let read = t.tls.reader().read(&mut buf[at..]);
                    buf.truncate(at + *read.as_ref().unwrap_or(&0));
                    match read {
                        Ok(n) => {
                            t.plain = t.plain.saturating_sub(n);
                            return Ok(n);
                        }
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(0),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock && ended => return Ok(0),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) => return Err(io_broken(e)),
                    }
                    match take_records(t)? {
                        Some(n) => {
                            ended = n == 0;
                            if let Some(s) = stall.as_deref_mut() {
                                s.last = Instant::now();
                            }
                            flush_tls(t).await?;
                        }
                        None => wait_readable(&t.tcp, stall.as_deref_mut()).await?,
                    }
                }
            }
        }
    }
}

/// Wait until the socket is readable; with `stall`, fail once no byte has come for that long.
async fn wait_readable(stream: &TcpStream, stall: Option<&mut Stall<'_>>) -> Result<(), TransportError> {
    match stall {
        None => stream.readable().await.map_err(io_broken),
        Some(s) => {
            poll_fn(|cx| {
                if let Poll::Ready(r) = stream.poll_read_ready(cx) {
                    return Poll::Ready(r.map_err(io_broken));
                }
                while s.sleep.as_mut().poll(cx).is_ready() {
                    let due = s.last + s.limit;
                    if Instant::now() >= due {
                        return Poll::Ready(Err(TransportError::Timeout(Cut::Stall(s.limit))));
                    }
                    s.sleep.as_mut().reset(due);
                }
                Poll::Pending
            })
            .await
        }
    }
}

/// The body's stall limit: the time of the last byte read, and the one timer that checks it.
pub struct Stall<'a> {
    limit: Duration,
    last: Instant,
    sleep: Pin<&'a mut Sleep>,
}

/// Read and parse the answer's head. `buf` receives the bytes read so far; on return, the head
/// is removed from its front and what follows it (the start of the body) is left.
pub async fn read_head(stream: &mut impl Source, buf: &mut Vec<u8>) -> Result<Head, TransportError> {
    buf.clear();
    buf.reserve(HEAD_READ);
    loop {
        if !buf.is_empty()
            && let Some((len, head)) = parse_head(buf)?
        {
            buf.drain(..len);
            match head {
                Some(head) => return Ok(head),
                // An informational answer: the real one follows.
                None => continue,
            }
        }
        if buf.len() >= MAX_HEAD {
            return Err(broken("message head is too large"));
        }
        if buf.len() == buf.capacity() {
            buf.reserve(buf.capacity().min(MAX_HEAD - buf.len()));
        }
        let room = buf.capacity() - buf.len();
        if stream.read_some(buf, room, None).await? == 0 {
            return Err(broken("connection closed before message completed"));
        }
    }
}

/// One head from the front of `buf`: `None` while incomplete; else its length and the head, or
/// `None` in its place for an informational answer to skip.
fn parse_head(buf: &[u8]) -> Result<Option<(usize, Option<Head>)>, TransportError> {
    let mut slots = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut res = httparse::Response::new(&mut slots);
    let len = match res.parse(buf) {
        Ok(httparse::Status::Complete(len)) => len,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(e) => return Err(broken(format!("invalid HTTP answer: {e}"))),
    };
    let status = res.code.expect("httparse completed");
    if !(100..=999).contains(&status) {
        return Err(broken("invalid HTTP status code"));
    }
    let http11 = res.version.expect("httparse completed") == 1;
    if status != 101 && (100..200).contains(&status) {
        return Ok(Some((len, None)));
    }
    let mut keep_alive = http11;
    let mut saw_close = false;
    let (mut te_last, mut te_seen) = (None::<&[u8]>, false);
    let (mut length, mut length_ok, mut length_seen) = (None::<u64>, true, false);
    let mut headers: Vec<(String, String)> = Vec::with_capacity(res.headers.len());
    let mut name_group: Vec<usize> = Vec::with_capacity(res.headers.len());
    for h in res.headers.iter() {
        let name = h.name.to_ascii_lowercase();
        let value = h.value;
        match name.as_str() {
            "connection" => {
                if saw_close || has_token(value, "close") {
                    saw_close = true;
                    keep_alive = false;
                } else if !keep_alive {
                    keep_alive = has_token(value, "keep-alive");
                }
            }
            "transfer-encoding" => {
                te_seen = true;
                te_last = Some(value);
            }
            "content-length" => {
                length_seen = true;
                if length_ok {
                    match content_length(value, length) {
                        Some(n) => length = Some(n),
                        None => length_ok = false,
                    }
                }
            }
            _ => {}
        }
        let g = headers.iter().position(|(n, _)| *n == name).map_or(headers.len(), |i| name_group[i]);
        name_group.push(g);
        headers.push((name, String::from_utf8_lossy(value).into_owned()));
    }
    let names_interleaved = name_group.windows(2).any(|w| w[0] > w[1]);
    if names_interleaved {
        let mut order: Vec<usize> = (0..headers.len()).collect();
        order.sort_by_key(|&i| name_group[i]);
        let mut taken: Vec<Option<(String, String)>> = headers.into_iter().map(Some).collect();
        headers = order.into_iter().map(|i| taken[i].take().expect("each header once")).collect();
    }
    let framing = match status {
        101 => {
            keep_alive = false;
            Framing::Empty
        }
        204 | 304 => Framing::Empty,
        _ if te_seen => {
            if !http11 {
                return Err(broken("unexpected transfer-encoding parsed"));
            }
            let chunked = te_last
                .and_then(|v| visible(v))
                .and_then(|v| v.rsplit(',').next())
                .is_some_and(|c| c.trim().eq_ignore_ascii_case("chunked"));
            if chunked { Framing::Chunked } else { Framing::Close }
        }
        _ if length_seen => match (length_ok, length) {
            (true, Some(n)) if n <= u64::MAX - 2 => Framing::Length(n),
            _ => return Err(broken("invalid content-length parsed")),
        },
        _ => Framing::Close,
    };
    if framing == Framing::Close {
        keep_alive = false;
    }
    Ok(Some((len, Some(Head { status, headers, keep_alive, framing }))))
}

/// The value as text when it is visible ASCII (hyper's `HeaderValue::to_str`).
fn visible(v: &[u8]) -> Option<&str> {
    v.iter().all(|&b| (32..127).contains(&b) || b == b'\t').then(|| std::str::from_utf8(v).expect("ASCII"))
}

fn has_token(v: &[u8], token: &str) -> bool {
    visible(v).is_some_and(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
}

/// Every comma-separated value of one `Content-Length` line, agreeing with `before`.
fn content_length(v: &[u8], mut before: Option<u64>) -> Option<u64> {
    for part in visible(v)?.split(',') {
        let digits = part.trim().as_bytes();
        if digits.is_empty() {
            return None;
        }
        let mut n = 0u64;
        for &d in digits {
            if !d.is_ascii_digit() {
                return None;
            }
            n = n.checked_mul(10)?.checked_add(u64::from(d - b'0'))?;
        }
        if before.is_some_and(|b| b != n) {
            return None;
        }
        before = Some(n);
    }
    before
}

/// Read the body `head` announces. `buf` holds what was read after the head. Returns the body
/// and whether the connection ended cleanly at its end (nothing read beyond it), so that it can
/// carry another request.
pub async fn read_body(
    stream: &mut impl Source,
    head: &Head,
    buf: &mut Vec<u8>,
    stall: Duration,
) -> Result<(Vec<u8>, bool), TransportError> {
    let last = Instant::now();
    let mut stall = Stall { limit: stall, last, sleep: pin!(tokio::time::sleep_until(last + stall)) };
    match head.framing {
        Framing::Empty => Ok((Vec::new(), buf.is_empty())),
        Framing::Length(n) => {
            if n > MAX_BODY as u64 {
                return Err(TransportError::TooLarge);
            }
            let n = n as usize;
            if buf.len() >= n {
                let rest_empty = buf.len() == n;
                buf.truncate(n);
                return Ok((std::mem::take(buf), rest_empty));
            }
            let mut body = Vec::with_capacity(n);
            body.extend_from_slice(buf);
            buf.clear();
            while body.len() < n {
                let room = n - body.len();
                if stream.read_some(&mut body, room, Some(&mut stall)).await? == 0 {
                    return Err(broken(
                        "error reading a body from connection: end of file before message length reached",
                    ));
                }
            }
            Ok((body, true))
        }
        Framing::Close => {
            let mut body = std::mem::take(buf);
            loop {
                if body.len() > MAX_BODY {
                    return Err(TransportError::TooLarge);
                }
                if body.capacity() - body.len() < 4096 {
                    body.reserve(body.len().clamp(HEAD_READ, 1 << 20));
                }
                let room = body.capacity() - body.len();
                if stream.read_some(&mut body, room, Some(&mut stall)).await? == 0 {
                    return Ok((body, false));
                }
            }
        }
        Framing::Chunked => read_chunked(stream, buf, &mut stall).await,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chunk {
    Start,
    Size,
    SizeLws,
    Extension,
    SizeLf,
    Body,
    BodyCr,
    BodyLf,
    Trailer,
    TrailerLf,
    EndCr,
    EndLf,
    End,
}

/// The chunked decoder's state between bytes (hyper's states and checks).
struct Chunked {
    state: Chunk,
    size: u64,
    extensions: u64,
    trailers: Option<Vec<u8>>,
    trailer_lines: usize,
}

impl Chunked {
    /// One framing byte (not chunk data).
    fn step(&mut self, b: u8) -> Result<(), TransportError> {
        let hex = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b + 10 - b'a'),
            b'A'..=b'F' => Some(b + 10 - b'A'),
            _ => None,
        };
        let add_digit = |size: u64, d: u8| {
            size.checked_mul(16)
                .and_then(|s| s.checked_add(u64::from(d)))
                .ok_or_else(|| broken("invalid chunk size: overflow"))
        };
        let put = |trailers: &mut Option<Vec<u8>>, b: u8| -> Result<(), TransportError> {
            let t = trailers.get_or_insert_with(|| Vec::with_capacity(64));
            t.push(b);
            if t.len() >= TRAILER_LIMIT {
                return Err(broken("chunk trailers bytes over limit"));
            }
            Ok(())
        };
        self.state = match (self.state, b) {
            (Chunk::Start, b) => match hex(b) {
                Some(d) => {
                    self.size = add_digit(self.size, d)?;
                    Chunk::Size
                }
                None => return Err(broken("Invalid chunk size line: missing size digit")),
            },
            (Chunk::Size, b) => match (hex(b), b) {
                (Some(d), _) => {
                    self.size = add_digit(self.size, d)?;
                    Chunk::Size
                }
                (None, b'\t' | b' ') => Chunk::SizeLws,
                (None, b';') => Chunk::Extension,
                (None, b'\r') => Chunk::SizeLf,
                _ => return Err(broken("Invalid chunk size line: Invalid Size")),
            },
            (Chunk::SizeLws, b'\t' | b' ') => Chunk::SizeLws,
            (Chunk::SizeLws, b';') => Chunk::Extension,
            (Chunk::SizeLws, b'\r') => Chunk::SizeLf,
            (Chunk::SizeLws, _) => return Err(broken("Invalid chunk size linear white space")),
            (Chunk::Extension, b'\r') => Chunk::SizeLf,
            (Chunk::Extension, b'\n') => return Err(broken("invalid chunk extension contains newline")),
            (Chunk::Extension, _) => {
                self.extensions += 1;
                if self.extensions >= EXTENSIONS_LIMIT {
                    return Err(broken("chunk extensions over limit"));
                }
                Chunk::Extension
            }
            (Chunk::SizeLf, b'\n') if self.size == 0 => Chunk::EndCr,
            (Chunk::SizeLf, b'\n') => Chunk::Body,
            (Chunk::SizeLf, _) => return Err(broken("Invalid chunk size LF")),
            (Chunk::BodyCr, b'\r') => Chunk::BodyLf,
            (Chunk::BodyCr, _) => return Err(broken("Invalid chunk body CR")),
            (Chunk::BodyLf, b'\n') => {
                self.size = 0;
                Chunk::Start
            }
            (Chunk::BodyLf, _) => return Err(broken("Invalid chunk body LF")),
            (Chunk::Trailer, b) => {
                put(&mut self.trailers, b)?;
                if b == b'\r' { Chunk::TrailerLf } else { Chunk::Trailer }
            }
            (Chunk::TrailerLf, b'\n') => {
                if self.trailer_lines >= MAX_HEADERS {
                    return Err(broken("chunk trailers count overflow"));
                }
                self.trailer_lines += 1;
                put(&mut self.trailers, b)?;
                Chunk::EndCr
            }
            (Chunk::TrailerLf, _) => return Err(broken("Invalid trailer end LF")),
            (Chunk::EndCr, b'\r') => {
                if self.trailers.is_some() {
                    put(&mut self.trailers, b)?;
                }
                Chunk::EndLf
            }
            (Chunk::EndCr, b) => {
                put(&mut self.trailers, b)?;
                Chunk::Trailer
            }
            (Chunk::EndLf, b'\n') => {
                if self.trailers.is_some() {
                    put(&mut self.trailers, b)?;
                }
                Chunk::End
            }
            (Chunk::EndLf, _) => return Err(broken("Invalid chunk end LF")),
            (Chunk::Body | Chunk::End, _) => unreachable!("not a framing byte"),
        };
        Ok(())
    }

    /// Trailers must parse as header lines (they are not used otherwise).
    fn check_trailers(&self) -> Result<(), TransportError> {
        let Some(t) = &self.trailers else { return Ok(()) };
        let mut slots = vec![httparse::EMPTY_HEADER; self.trailer_lines];
        match httparse::parse_headers(t, &mut slots) {
            Ok(httparse::Status::Complete(_)) => Ok(()),
            Ok(httparse::Status::Partial) => Err(broken("Partial header")),
            Err(e) => Err(broken(e.to_string())),
        }
    }
}

async fn read_chunked(
    stream: &mut impl Source,
    buf: &mut Vec<u8>,
    stall: &mut Stall<'_>,
) -> Result<(Vec<u8>, bool), TransportError> {
    let mut c = Chunked { state: Chunk::Start, size: 0, extensions: 0, trailers: None, trailer_lines: 0 };
    let mut body: Vec<u8> = Vec::new();
    let mut at = 0;
    loop {
        while at < buf.len() && c.state != Chunk::End {
            if c.state == Chunk::Body {
                let take = (buf.len() - at).min(usize::try_from(c.size).unwrap_or(usize::MAX));
                body.extend_from_slice(&buf[at..at + take]);
                at += take;
                c.size -= take as u64;
                if body.len() > MAX_BODY {
                    return Err(TransportError::TooLarge);
                }
                if c.size == 0 {
                    c.state = Chunk::BodyCr;
                }
            } else {
                c.step(buf[at])?;
                at += 1;
            }
        }
        if c.state == Chunk::End {
            c.check_trailers()?;
            return Ok((body, at == buf.len()));
        }
        buf.clear();
        at = 0;
        if c.state == Chunk::Body {
            let want = usize::try_from(c.size).unwrap_or(usize::MAX).min(MAX_BODY + 1 - body.len().min(MAX_BODY));
            if body.capacity() - body.len() < want {
                body.reserve(want);
            }
            let room = want.min(body.capacity() - body.len());
            let n = stream.read_some(&mut body, room, Some(stall)).await?;
            if n == 0 {
                return Err(broken("error reading a body from connection: unexpected end of file"));
            }
            c.size -= n as u64;
            if body.len() > MAX_BODY {
                return Err(TransportError::TooLarge);
            }
            if c.size == 0 {
                c.state = Chunk::BodyCr;
            }
        } else {
            buf.reserve(HEAD_READ);
            let room = buf.capacity() - buf.len();
            if stream.read_some(buf, room, Some(stall)).await? == 0 {
                return Err(broken("error reading a body from connection: unexpected end of file"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(bytes: &[u8]) -> Result<Head, TransportError> {
        match parse_head(bytes)? {
            Some((len, Some(h))) => {
                assert_eq!(len, bytes.len());
                Ok(h)
            }
            Some((_, None)) => panic!("informational"),
            None => panic!("partial"),
        }
    }

    #[test]
    fn framing_follows_hypers_client_rule() {
        let f = |b: &[u8]| head(b).map(|h| (h.framing, h.keep_alive));
        assert_eq!(f(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\n").unwrap(), (Framing::Length(5), true));
        assert_eq!(
            f(b"HTTP/1.1 200 OK\r\nContent-Length: 5, 5\r\ncontent-length: 5\r\n\r\n").unwrap(),
            (Framing::Length(5), true)
        );
        assert!(f(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\ncontent-length: 6\r\n\r\n").is_err());
        assert!(f(b"HTTP/1.1 200 OK\r\ncontent-length: +5\r\n\r\n").is_err());
        assert!(f(b"HTTP/1.1 200 OK\r\ncontent-length: \r\n\r\n").is_err());
        assert_eq!(
            f(b"HTTP/1.1 200 OK\r\ntransfer-encoding: gzip, Chunked\r\ncontent-length: 5\r\n\r\n").unwrap(),
            (Framing::Chunked, true)
        );
        assert_eq!(
            f(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ntransfer-encoding: gzip\r\n\r\n").unwrap(),
            (Framing::Close, false)
        );
        assert!(f(b"HTTP/1.0 200 OK\r\ntransfer-encoding: chunked\r\n\r\n").is_err());
        assert_eq!(f(b"HTTP/1.1 200 OK\r\n\r\n").unwrap(), (Framing::Close, false));
        assert_eq!(f(b"HTTP/1.1 204 No Content\r\ncontent-length: 9\r\n\r\n").unwrap(), (Framing::Empty, true));
        assert_eq!(f(b"HTTP/1.1 304 Not Modified\r\n\r\n").unwrap(), (Framing::Empty, true));
        assert_eq!(f(b"HTTP/1.1 101 Switching\r\n\r\n").unwrap(), (Framing::Empty, false));
        // Keep-alive: HTTP/1.1 unless a close; HTTP/1.0 only when asked, and a close wins.
        assert_eq!(
            f(b"HTTP/1.1 200 OK\r\nconnection: keep-alive, Close\r\ncontent-length: 0\r\n\r\n").unwrap(),
            (Framing::Length(0), false)
        );
        assert_eq!(f(b"HTTP/1.0 200 OK\r\ncontent-length: 0\r\n\r\n").unwrap(), (Framing::Length(0), false));
        assert_eq!(
            f(b"HTTP/1.0 200 OK\r\nConnection: keep-alive\r\ncontent-length: 0\r\n\r\n").unwrap(),
            (Framing::Length(0), true)
        );
        assert_eq!(
            f(b"HTTP/1.0 200 OK\r\nconnection: close\r\nconnection: keep-alive\r\ncontent-length: 0\r\n\r\n").unwrap(),
            (Framing::Length(0), false)
        );
        assert!(f(b"HTTP/1.1 099 Low\r\n\r\n").is_err());
        assert!(f(b"HTTP/2 200 OK\r\n\r\n").is_err());
    }

    #[test]
    fn informational_answers_are_skipped_and_partial_heads_wait() {
        assert!(matches!(parse_head(b"HTTP/1.1 100 Continue\r\n\r\n"), Ok(Some((25, None)))));
        assert!(matches!(parse_head(b"HTTP/1.1 103 Early Hints\r\nlink: x\r\n\r\nHTTP/1.1 200"), Ok(Some((37, None)))));
        assert!(matches!(parse_head(b"HTTP/1.1 200 OK\r\ncontent-len"), Ok(None)));
    }

    #[test]
    fn headers_come_grouped_by_name_in_first_seen_order() {
        let h = head(b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nX-One: 1\r\nset-cookie: b=2\r\nContent-Length: 0\r\nX-ONE: 2\r\n\r\n").unwrap();
        let got: Vec<(&str, &str)> = h.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            got,
            [("set-cookie", "a=1"), ("set-cookie", "b=2"), ("x-one", "1"), ("x-one", "2"), ("content-length", "0")]
        );
        assert_eq!(h.status, 200);
        let h = head(b"HTTP/1.1 200 OK\r\nX-A: 1\r\nx-a: 2\r\nX-B: 3\r\nContent-Length: 0\r\n\r\n").unwrap();
        let got: Vec<(&str, &str)> = h.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            got,
            [("x-a", "1"), ("x-a", "2"), ("x-b", "3"), ("content-length", "0")],
            "already grouped: kept as sent"
        );
    }

    fn dechunk(input: &[u8]) -> Result<Vec<u8>, TransportError> {
        let mut c = Chunked { state: Chunk::Start, size: 0, extensions: 0, trailers: None, trailer_lines: 0 };
        let mut body = Vec::new();
        let mut i = 0;
        while c.state != Chunk::End {
            let Some(&b) = input.get(i) else { return Err(broken("short")) };
            if c.state == Chunk::Body {
                body.push(b);
                c.size -= 1;
                if c.size == 0 {
                    c.state = Chunk::BodyCr;
                }
            } else {
                c.step(b)?;
            }
            i += 1;
        }
        c.check_trailers()?;
        assert_eq!(i, input.len(), "all consumed");
        Ok(body)
    }

    #[test]
    fn chunked_framing_is_checked_as_hyper_checks_it() {
        assert_eq!(dechunk(b"5\r\nhello\r\n0\r\n\r\n").unwrap(), b"hello");
        assert_eq!(dechunk(b"3 ;a=b\r\nabc\r\nA\r\n0123456789\r\n0\r\nx-t: 1\r\n\r\n").unwrap(), b"abc0123456789");
        assert!(dechunk(b";\r\n").is_err(), "a size digit first");
        assert!(dechunk(b"5 5\r\n").is_err(), "no digits after white space");
        assert!(dechunk(b"5\nhello").is_err(), "CR before LF");
        assert!(dechunk(b"5;x\nhello").is_err(), "no bare LF in extensions");
        assert!(dechunk(b"5\r\nhelloX").is_err(), "CRLF after the data");
        assert!(dechunk(b"10000000000000000\r\n").is_err(), "size overflow");
        assert!(dechunk(b"0\r\nnot a header\r\n\r\n").is_err(), "trailers parse as headers");
        let mut many = b"0\r\n".to_vec();
        for _ in 0..101 {
            many.extend_from_slice(b"a: b\r\n");
        }
        many.extend_from_slice(b"\r\n");
        assert!(dechunk(&many).is_err(), "at most 100 trailer lines");
    }

    /// What a client made of one answer: the answer and whether its connection would carry the
    /// next request, or the kind of failure.
    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        Answer { status: u16, headers: Vec<(String, String)>, body: Vec<u8>, reused: bool },
        Broken,
        TooLarge,
        Stall,
    }

    fn kind(e: &TransportError) -> Outcome {
        match e {
            TransportError::Connection(_) => Outcome::Broken,
            TransportError::Tls(e) => panic!("TLS failed: {e}"),
            TransportError::TooLarge => Outcome::TooLarge,
            TransportError::Timeout(_) => Outcome::Stall,
            TransportError::Unsupported(e) => panic!("{e}"),
            TransportError::NoTurn | TransportError::Stopped => panic!("{e}: h1 never queues"),
            TransportError::Compressed(e) => panic!("{e}: h1 never decodes"),
            TransportError::Proxy(e) | TransportError::Unreached(e) | TransportError::Solver(e) => {
                panic!("{e}: h1 never meets a proxy or a solver")
            }
        }
    }

    /// A test site's address, and word that it has written every piece and closed or holds the
    /// connection (or gave up): only then is the connection checked for what came after the
    /// answer, so that the check does not depend on how soon the site's thread runs again
    /// (an emulator under load ran it 20 ms late).
    type Site = (std::net::SocketAddr, tokio::sync::oneshot::Receiver<()>);

    /// A site that answers one connection with `pieces`, a few milliseconds apart, then closes
    /// it or holds it open.
    async fn one_answer(pieces: Vec<Vec<u8>>, close: bool) -> Site {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (done, finished) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            for p in pieces {
                if s.write_all(&p).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            if close {
                drop(s);
                let _ = done.send(());
            } else {
                let _ = done.send(());
                let _ = s.read(&mut chunk).await;
            }
        });
        (addr, finished)
    }

    fn still_open_now(s: &TcpStream) -> bool {
        crate::transport::tests_still_open(s)
    }

    async fn via_hyper((addr, site_done): Site) -> Outcome {
        use http_body_util::{BodyExt as _, Full};
        let stream = TcpStream::connect(addr).await.expect("connect");
        let (mut sender, mut conn) = hyper::client::conn::http1::Builder::new()
            .handshake::<_, Full<bytes::Bytes>>(hyper_util::rt::TokioIo::new(stream))
            .await
            .expect("handshake");
        let req = hyper::Request::get("/x")
            .header(hyper::header::HOST, addr.to_string())
            .body(Full::new(bytes::Bytes::new()))
            .expect("request");
        let exchange = async {
            let resp = sender.send_request(req).await.map_err(|e| TransportError::Connection(e.to_string()))?;
            let status = resp.status().as_u16();
            let says = |word: &str| {
                resp.headers()
                    .get_all(hyper::header::CONNECTION)
                    .iter()
                    .any(|v| v.to_str().is_ok_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(word))))
            };
            let keep = match resp.version() {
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
                let frame = frame.map_err(|e| TransportError::Connection(e.to_string()))?;
                if let Ok(d) = frame.into_data() {
                    out.extend_from_slice(&d);
                    if out.len() > MAX_BODY {
                        return Err(TransportError::TooLarge);
                    }
                }
            }
            drop(sender);
            Ok::<_, TransportError>((status, headers, out, keep))
        };
        let mut exchange = pin!(exchange);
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
            Ok(x) => x,
            Err(e) => return kind(&e),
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
                if parts.read_buf.is_empty() {
                    let _ = site_done.await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    reused = still_open_now(&parts.io.into_inner());
                }
            }
        }
        Outcome::Answer { status, headers, body, reused }
    }

    /// The same site behind TLS (the test CA's certificate for `localhost`), each piece in
    /// records of its own; a site that closes says so first (`close_notify`) when `tidy`.
    fn one_answer_tls(pieces: Vec<Vec<u8>>, close: bool, tidy: bool) -> Site {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (done, finished) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().expect("accept");
            let tls = rustls::ServerConnection::new(crate::tls::testing::pki().site.clone()).expect("server");
            let mut s = rustls::StreamOwned::new(tls, s);
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            for p in pieces {
                if s.write_all(&p).and_then(|()| s.flush()).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if !close {
                let _ = done.send(());
                let _ = s.read(&mut chunk);
                return;
            }
            if tidy {
                s.conn.send_close_notify();
                let _ = s.flush();
            }
            drop(s);
            let _ = done.send(());
        });
        (addr, finished)
    }

    async fn via_h1((addr, finished): Site) -> Outcome {
        via_h1_on(Conn::Plain(TcpStream::connect(addr).await.expect("connect")), addr, finished).await
    }

    async fn via_h1_tls((addr, finished): Site) -> Outcome {
        let tcp = TcpStream::connect(addr).await.expect("connect");
        let name = rustls::pki_types::ServerName::try_from("localhost").expect("name");
        let conn = handshake(tcp, crate::tls::testing::pki().client.clone(), name, false).await.expect("handshake");
        via_h1_on(conn, addr, finished).await
    }

    /// How long a test site's answer may go without a byte. 32-bit ARM's tests run only under
    /// qemu-user: on a loaded runner a site there once went unscheduled past 5 s.
    const STALL: Duration = if cfg!(target_arch = "arm") { Duration::from_secs(60) } else { Duration::from_secs(5) };

    async fn via_h1_on(
        mut stream: Conn,
        addr: std::net::SocketAddr,
        finished: tokio::sync::oneshot::Receiver<()>,
    ) -> Outcome {
        let request = format!("GET /x HTTP/1.1\r\nhost: {addr}\r\n\r\n");
        let mut buf = Vec::new();
        let head = match async {
            write_all(&mut stream, request.as_bytes()).await?;
            read_head(&mut stream, &mut buf).await
        }
        .await
        {
            Ok(h) => h,
            Err(e) => return kind(&e),
        };
        match read_body(&mut stream, &head, &mut buf, STALL).await {
            Err(e) => kind(&e),
            Ok((body, clean)) => {
                let mut reused = false;
                if head.keep_alive && clean && stream.nothing_buffered() {
                    let _ = finished.await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    reused = still_open_now(stream.tcp());
                }
                Outcome::Answer { status: head.status, headers: head.headers, body, reused }
            }
        }
    }

    /// `bytes` cut at `cuts` (offsets), so that heads, sizes and CRLFs arrive in pieces.
    fn cut(bytes: &[u8], cuts: &[usize]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut from = 0;
        for &c in cuts.iter().filter(|&&c| c > 0 && c < bytes.len()) {
            if c > from {
                out.push(bytes[from..c].to_vec());
                from = c;
            }
        }
        out.push(bytes[from..].to_vec());
        out
    }

    fn cases() -> Vec<(&'static str, Vec<u8>, bool)> {
        let big: Vec<u8> = (0..200_000u32).map(|i| b'a' + (i % 26) as u8).collect();
        let mut with_big = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", big.len()).into_bytes();
        with_big.extend_from_slice(&big);
        let mut chunked_big = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for piece in big.chunks(70_000) {
            chunked_big.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            chunked_big.extend_from_slice(piece);
            chunked_big.extend_from_slice(b"\r\n");
        }
        chunked_big.extend_from_slice(b"0\r\n\r\n");
        let many_headers: String = (0..101).map(|i| format!("x-{i}: v\r\n")).collect();
        let cases: Vec<(&str, Vec<u8>, bool)> = vec![
            ("length", b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A: 1\r\n\r\nhello".to_vec(), false),
            ("length, large", with_big.clone(), false),
            ("chunked", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trailer: t\r\n\r\n".to_vec(), false),
            ("chunked, large", chunked_big.clone(), false),
            ("chunked, upper-case hex and white space", b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nA \t\r\n0123456789\r\n0\r\n\r\n".to_vec(), false),
            ("chunked, no CRLF after data", b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhelloXX0\r\n\r\n".to_vec(), true),
            ("chunked, bad trailer", b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n0\r\nno colon\r\n\r\n".to_vec(), true),
            ("chunked, truncated", b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n10\r\nshort".to_vec(), true),
            ("chunked wins over length", b"HTTP/1.1 200 OK\r\ncontent-length: 3\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n".to_vec(), false),
            ("not chunked: to the close", b"HTTP/1.1 200 OK\r\ntransfer-encoding: gzip\r\n\r\nraw bytes".to_vec(), true),
            ("no length: to the close", b"HTTP/1.1 200 OK\r\nServer: x\r\n\r\nuntil the end".to_vec(), true),
            ("length, truncated", b"HTTP/1.1 200 OK\r\ncontent-length: 50\r\n\r\nshort".to_vec(), true),
            ("length, bytes after the body", b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nokEXTRA".to_vec(), false),
            ("lengths that agree", b"HTTP/1.1 200 OK\r\ncontent-length: 2, 2\r\ncontent-length: 2\r\n\r\nok".to_vec(), false),
            ("lengths that differ", b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncontent-length: 3\r\n\r\nok".to_vec(), true),
            ("bad length", b"HTTP/1.1 200 OK\r\ncontent-length: two\r\n\r\nok".to_vec(), true),
            ("continue first", b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec(), false),
            ("early hints first", b"HTTP/1.1 103 Early Hints\r\nlink: </a>\r\n\r\nHTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n".to_vec(), false),
            ("no content", b"HTTP/1.1 204 No Content\r\ncontent-length: 4\r\n\r\n".to_vec(), false),
            ("not modified", b"HTTP/1.1 304 Not Modified\r\n\r\n".to_vec(), false),
            ("close said", b"HTTP/1.1 200 OK\r\nConnection: close\r\ncontent-length: 2\r\n\r\nok".to_vec(), true),
            ("HTTP/1.0", b"HTTP/1.0 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec(), false),
            ("HTTP/1.0 keep-alive", b"HTTP/1.0 200 OK\r\nConnection: Keep-Alive\r\ncontent-length: 2\r\n\r\nok".to_vec(), false),
            ("HTTP/1.0 chunked", b"HTTP/1.0 200 OK\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(), true),
            ("repeated names", b"HTTP/1.1 302 Found\r\nSet-Cookie: a=1\r\nLocation: /b\r\nset-cookie: b=2\r\nX-Odd: caf\xc3\xa9\r\ncontent-length: 0\r\n\r\n".to_vec(), false),
            ("too many headers", format!("HTTP/1.1 200 OK\r\n{many_headers}content-length: 0\r\n\r\n").into_bytes(), true),
            ("folded header", b"HTTP/1.1 200 OK\r\nX-A: one\r\n two\r\ncontent-length: 0\r\n\r\n".to_vec(), true),
            ("garbage", b"<html>not http</html>\r\n\r\n".to_vec(), true),
            ("closed before a head", b"HTTP/1.1 200 OK\r\ncontent-le".to_vec(), true),
            ("odd status", b"HTTP/1.1 599 Whatever\r\ncontent-length: 1\r\n\r\nx".to_vec(), false),
            ("bare LF lines", b"HTTP/1.1 200 OK\ncontent-length: 2\n\nok".to_vec(), false),
        ];
        cases
    }

    /// The cuts every case is sent in: whole, at some points of the head, at every byte.
    fn cuts_of(bytes: &[u8]) -> [Vec<usize>; 3] {
        [
            vec![],
            vec![1, 17, 18, 30, 31, 40, 41, 42, 43, 44, 45, 50, 60, 66, 67, 68, 69, 70, 80, 90, 100],
            (0..bytes.len().min(200)).collect::<Vec<_>>(),
        ]
    }

    #[tokio::test]
    async fn reads_as_hypers_client_did() {
        for (name, bytes, close) in cases() {
            for cuts in cuts_of(&bytes) {
                let pieces = cut(&bytes, &cuts);
                let want = via_hyper(one_answer(pieces.clone(), close).await).await;
                let got = via_h1(one_answer(pieces, close).await).await;
                assert_eq!(got, want, "{name}, cut at {cuts:?}");
            }
        }
    }

    /// Over TLS every answer reads as it does over a plain socket, whether the site's records
    /// cut the head and the chunks anywhere, and whether a closing site says so first or not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tls_reads_as_plain_does() {
        let mut pending = Vec::new();
        for (name, bytes, close) in cases() {
            for cuts in cuts_of(&bytes) {
                for tidy in if close { vec![true, false] } else { vec![true] } {
                    let pieces = cut(&bytes, &cuts);
                    let cuts = cuts.clone();
                    pending.push(tokio::spawn(async move {
                        let want = via_h1(one_answer(pieces.clone(), close).await).await;
                        let got = via_h1_tls(one_answer_tls(pieces, close, tidy)).await;
                        assert_eq!(got, want, "{name}, cut at {cuts:?}, tidy close {tidy}");
                    }));
                }
            }
        }
        for p in pending {
            p.await.expect("case");
        }
    }

    #[tokio::test]
    async fn a_body_announced_too_large_is_refused_unread() {
        let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\nabc", MAX_BODY + 1).into_bytes();
        assert_eq!(via_h1(one_answer(vec![head], false).await).await, Outcome::TooLarge);
    }
}
