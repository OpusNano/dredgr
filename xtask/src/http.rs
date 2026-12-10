//! A small blocking HTTP client for driving the rig. Non-2xx statuses are results, not errors:
//! the harness is as interested in failures as in successes.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Unix microseconds just before the request was sent and just after the body was read.
    pub sent_us: u64,
    pub done_us: u64,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("expected JSON ({e}): {:.300}", self.body))
    }

    pub fn total_ms(&self) -> f64 {
        (self.done_us - self.sent_us) as f64 / 1000.0
    }
}

/// What the measuring client (the lean client below: [`get`], [`get_bytes`], [`get_pieces`])
/// asked of one `host:port` since the program started: requests sent, answered with a 2xx
/// status, failed (another status, or no answer at all), and the answers' body bytes. A bench row
/// records the difference since the row before (`work` in its extras), so a row shows that its
/// requests were made and answered.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Work {
    pub requests: u64,
    pub answered: u64,
    pub errors: u64,
    pub bytes: u64,
}

impl Work {
    pub fn since(self, earlier: Work) -> Work {
        Work {
            requests: self.requests - earlier.requests,
            answered: self.answered - earlier.answered,
            errors: self.errors - earlier.errors,
            bytes: self.bytes - earlier.bytes,
        }
    }
}

static WORK: Mutex<BTreeMap<String, Work>> = Mutex::new(BTreeMap::new());

/// The measuring client's work towards this `host:port` so far.
pub fn work_of(authority: &str) -> Work {
    WORK.lock().expect("work lock").get(authority).copied().unwrap_or_default()
}

/// Count one request of the lean client, after its answer was read (outside the time it took).
fn count(url: &str, result: &Result<(Reply, Vec<u8>), String>) {
    let authority = url.strip_prefix("http://").unwrap_or(url).split(['/', '?']).next().unwrap_or("");
    let mut work = WORK.lock().expect("work lock");
    let w = work.entry(authority.to_string()).or_default();
    w.requests += 1;
    match result {
        Ok((reply, bytes)) if (200..300).contains(&reply.status) => {
            w.answered += 1;
            w.bytes += (reply.body.len() + bytes.len()) as u64;
        }
        Ok((reply, bytes)) => {
            w.errors += 1;
            w.bytes += (reply.body.len() + bytes.len()) as u64;
        }
        Err(_) => w.errors += 1,
    }
}

pub fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_micros() as u64
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    // Keep-alive towards the system under test, as the *arr apps' HTTP client does.
    AGENT.get_or_init(|| ureq::AgentBuilder::new().max_idle_connections_per_host(256).redirects(0).build())
}

pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    timeout_s: u64,
) -> Result<Reply, String> {
    let (mut reply, bytes) = request_bytes(method, url, headers, body, timeout_s)?;
    reply.body = String::from_utf8_lossy(&bytes).into_owned();
    Ok(reply)
}

/// [`request`] for a body that need not be UTF-8 (a page in a legacy encoding): the reply, its
/// `body` left empty, and the body's bytes.
pub fn request_bytes(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    timeout_s: u64,
) -> Result<(Reply, Vec<u8>), String> {
    let mut req = agent().request(method, url).timeout(Duration::from_secs(timeout_s));
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let sent_us = now_us();
    let result = match body {
        Some(b) => req.send_string(b),
        None => req.call(),
    };
    let resp = match result {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(ureq::Error::Transport(t)) => return Err(t.to_string()),
    };
    let status = resp.status();
    let headers =
        resp.headers_names().into_iter().filter_map(|n| resp.header(&n).map(|v| (n.clone(), v.to_string()))).collect();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader(), &mut bytes).map_err(|e| format!("reading body: {e}"))?;
    Ok((Reply { status, headers, body: String::new(), sent_us, done_us: now_us() }, bytes))
}

/// A GET whose body is bytes (a torrent file): status and body length.
pub fn get_len(url: &str, timeout_s: u64) -> Result<(u16, usize), String> {
    let resp = match agent().get(url).timeout(Duration::from_secs(timeout_s)).call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(ureq::Error::Transport(t)) => return Err(t.to_string()),
    };
    let status = resp.status();
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader(), &mut body).map_err(|e| format!("reading body: {e}"))?;
    Ok((status, body.len()))
}

/// A GET through the lean client below: every timed request of the bench goes this way, for
/// Prowlarr and dredgr alike.
pub fn get(url: &str, timeout_s: u64) -> Result<Reply, String> {
    lean::get(url, Duration::from_secs(timeout_s), true).map(|(reply, _)| reply)
}

/// The same for a body of bytes (a torrent file): the reply, its `body` left empty, and the body.
pub fn get_bytes(url: &str, timeout_s: u64) -> Result<(Reply, Vec<u8>), String> {
    lean::get(url, Duration::from_secs(timeout_s), false)
}

/// A GET of a body sent in pieces as they are ready (server-sent events), with the
/// `Accept` header given: the reply, and for every piece as it came (a chunk of a chunked body,
/// else the whole body) the body's length once it was read and the Unix microseconds when the
/// read that completed it returned.
pub fn get_pieces(url: &str, accept: &str, timeout_s: u64) -> Result<(Reply, Vec<(usize, u64)>), String> {
    let mut arrivals = Vec::new();
    let (reply, _) = lean::request(url, accept, Duration::from_secs(timeout_s), true, Some(&mut arrivals))?;
    Ok((reply, arrivals))
}

/// Lets the client read each answer into memory it has used before: by default glibc maps a
/// block over 128 kB on its own and gives freed space at the heap's top back to the kernel, so
/// every answer's read page-faults (19 to 35 faults a search for a 141 kB answer, measured) and
/// the bench counts that as the system's time. Call before other threads start.
pub fn reuse_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `mallopt` only changes allocator parameters; called before other threads start.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 4 << 20);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 32 << 20);
    }
}

/// A small HTTP/1.1 client for the measured requests: kept-alive
/// plain sockets, one large read per available chunk, the body read straight into its final
/// buffer, so that the bench measures the systems under test, not itself.
mod lean {
    use std::collections::HashMap;
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::{Reply, now_us};

    static IDLE: Mutex<Option<HashMap<String, Vec<TcpStream>>>> = Mutex::new(None);

    fn checkout(authority: &str) -> Option<TcpStream> {
        let mut idle = IDLE.lock().expect("idle lock");
        let list = idle.get_or_insert_with(HashMap::new).get_mut(authority)?;
        while let Some(s) = list.pop() {
            // Still open and nothing unasked waiting: a peek that would block.
            let open = s.set_nonblocking(true).is_ok()
                && matches!(s.peek(&mut [0u8; 1]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
            if open && s.set_nonblocking(false).is_ok() {
                return Some(s);
            }
        }
        None
    }

    fn checkin(authority: &str, s: TcpStream) {
        IDLE.lock()
            .expect("idle lock")
            .get_or_insert_with(HashMap::new)
            .entry(authority.to_string())
            .or_default()
            .push(s);
    }

    /// With `text` the body is checked as UTF-8 and returned in the reply (inside the timed span);
    /// without, the reply's `body` stays empty and the bytes come beside it.
    pub fn get(url: &str, timeout: Duration, text: bool) -> Result<(Reply, Vec<u8>), String> {
        request(url, "*/*", timeout, text, None)
    }

    /// [`get`] with an `Accept` header of the caller's, and with `arrivals` the body's length
    /// after every piece and when it came (see [`super::get_pieces`]).
    pub fn request(
        url: &str,
        accept: &str,
        timeout: Duration,
        text: bool,
        arrivals: Option<&mut Vec<(usize, u64)>>,
    ) -> Result<(Reply, Vec<u8>), String> {
        let result = exchange(url, accept, timeout, text, arrivals);
        super::count(url, &result);
        result
    }

    fn exchange(
        url: &str,
        accept: &str,
        timeout: Duration,
        text: bool,
        arrivals: Option<&mut Vec<(usize, u64)>>,
    ) -> Result<(Reply, Vec<u8>), String> {
        let rest = url.strip_prefix("http://").ok_or_else(|| format!("not an http URL: {url}"))?;
        let (authority, target) = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_string()),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, "/".to_string()),
        };
        let deadline = Instant::now() + timeout;
        let sent_us = now_us();
        let mut stream = match checkout(authority) {
            Some(s) => s,
            None => {
                use std::net::ToSocketAddrs as _;
                let addr = authority
                    .to_socket_addrs()
                    .map_err(|e| format!("{authority}: {e}"))?
                    .next()
                    .ok_or_else(|| format!("{authority}: no address"))?;
                let s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect {authority}: {e}"))?;
                s.set_nodelay(true).map_err(|e| e.to_string())?;
                s
            }
        };
        let head = format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: {accept}\r\n\r\n");
        stream.write_all(head.as_bytes()).map_err(|e| format!("write: {e}"))?;
        let (reply, keep) = read_response(&mut stream, deadline, sent_us, text, arrivals)?;
        if keep {
            checkin(authority, stream);
        }
        Ok(reply)
    }

    /// Read once into `buf` within the deadline (for heads and chunked bodies); 0 means the
    /// peer closed.
    fn fill(stream: &mut TcpStream, buf: &mut Vec<u8>, deadline: Instant) -> Result<usize, String> {
        set_deadline(stream, deadline)?;
        let mut tmp = [0u8; 64 * 1024];
        let n = stream.read(&mut tmp).map_err(read_error)?;
        buf.extend_from_slice(&tmp[..n]);
        Ok(n)
    }

    fn set_deadline(stream: &TcpStream, deadline: Instant) -> Result<(), String> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out".into());
        }
        stream.set_read_timeout(Some(left)).map_err(|e| e.to_string())
    }

    fn read_error(e: std::io::Error) -> String {
        if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
            "timed out".into()
        } else {
            e.to_string()
        }
    }

    fn read_response(
        stream: &mut TcpStream,
        deadline: Instant,
        sent_us: u64,
        text: bool,
        mut arrivals: Option<&mut Vec<(usize, u64)>>,
    ) -> Result<((Reply, Vec<u8>), bool), String> {
        let mut buf: Vec<u8> = Vec::new();
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if fill(stream, &mut buf, deadline)? == 0 {
                return Err("connection closed before the answer's head".into());
            }
        };
        let head = std::str::from_utf8(&buf[..end]).map_err(|_| "head is not UTF-8".to_string())?;
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let mut parts = status_line.splitn(3, ' ');
        let version = parts.next().unwrap_or("");
        let status: u16 =
            parts.next().and_then(|c| c.parse().ok()).ok_or_else(|| format!("bad status line: {status_line}"))?;
        let headers: Vec<(String, String)> = lines
            .filter(|l| !l.is_empty())
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let close = header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close")) || version != "HTTP/1.1";
        let chunked = header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let length: Option<usize> = header("content-length").and_then(|v| v.parse().ok());
        let mut rest = buf.split_off(end);
        let (body, keep) = if status == 204 || status == 304 || (100..200).contains(&status) {
            (Vec::new(), !close)
        } else if chunked {
            (read_chunked(stream, rest, deadline, arrivals.as_deref_mut())?, !close)
        } else if let Some(n) = length {
            // Straight into the body's own buffer: `read_to_end` reads into its spare capacity
            // without zeroing it first. Each read waits at most the time left at the start.
            if rest.len() < n {
                let need = n - rest.len();
                rest.reserve_exact(need);
                set_deadline(stream, deadline)?;
                stream.take(need as u64).read_to_end(&mut rest).map_err(read_error)?;
                if rest.len() < n {
                    return Err("connection closed inside the body".into());
                }
            }
            rest.truncate(n);
            (rest, !close)
        } else {
            while fill(stream, &mut rest, deadline)? > 0 {}
            (rest, false)
        };
        if !chunked && let Some(a) = arrivals {
            a.push((body.len(), now_us()));
        }
        let (body, bytes) = if text {
            (String::from_utf8(body).map_err(|e| format!("body is not UTF-8: {e}"))?, Vec::new())
        } else {
            (String::new(), body)
        };
        Ok(((Reply { status, headers, body, sent_us, done_us: now_us() }, bytes), keep))
    }

    /// A chunked body, decoded; with `arrivals`, the decoded length after each chunk and when the
    /// read that completed it returned (the head's read for chunks that came with the head).
    fn read_chunked(
        stream: &mut TcpStream,
        mut raw: Vec<u8>,
        deadline: Instant,
        mut arrivals: Option<&mut Vec<(usize, u64)>>,
    ) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut at = 0;
        let last_read_us = std::cell::Cell::new(now_us());
        let read = |stream: &mut TcpStream, raw: &mut Vec<u8>| {
            let n = fill(stream, raw, deadline)?;
            last_read_us.set(now_us());
            Ok::<usize, String>(n)
        };
        loop {
            let line_end = loop {
                if let Some(i) = raw[at..].windows(2).position(|w| w == b"\r\n") {
                    break at + i;
                }
                if read(stream, &mut raw)? == 0 {
                    return Err("connection closed inside a chunked body".into());
                }
            };
            let size_text = std::str::from_utf8(&raw[at..line_end]).map_err(|_| "bad chunk size".to_string())?;
            let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| format!("bad chunk size {size_text:?}"))?;
            let data = line_end + 2;
            if size == 0 {
                // Trailers, then the empty line.
                loop {
                    if let Some(i) = raw[data..].windows(2).position(|w| w == b"\r\n") {
                        if i == 0 {
                            return Ok(out);
                        }
                        let after = data + i + 2;
                        raw.drain(data..after);
                        continue;
                    }
                    if read(stream, &mut raw)? == 0 {
                        return Err("connection closed inside the trailers".into());
                    }
                }
            }
            while raw.len() < data + size + 2 {
                if read(stream, &mut raw)? == 0 {
                    return Err("connection closed inside a chunk".into());
                }
            }
            out.extend_from_slice(&raw[data..data + size]);
            if let Some(a) = arrivals.as_deref_mut() {
                a.push((out.len(), last_read_us.get()));
            }
            at = data + size + 2;
        }
    }

    #[cfg(test)]
    mod tests {
        use std::io::{Read as _, Write as _};

        /// A one-shot server: answers each request on one connection with the next canned
        /// answer; returns its address.
        fn serve(answers: Vec<&'static [u8]>) -> String {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = l.local_addr().expect("addr").to_string();
            std::thread::spawn(move || {
                let (mut s, _) = l.accept().expect("accept");
                for a in answers {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = s.read(&mut chunk).expect("read");
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    s.write_all(a).expect("write");
                }
            });
            addr
        }

        #[test]
        fn lengths_chunks_and_keep_alive() {
            let addr = serve(vec![
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A: b\r\n\r\nhello",
                b"HTTP/1.1 429 Too Many\r\nTransfer-Encoding: chunked\r\nRetry-After: 60\r\n\r\n3\r\nabc\r\n4;x=y\r\ndefg\r\n0\r\nT: 1\r\n\r\n",
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
            ]);
            let t = std::time::Duration::from_secs(5);
            let get = |u: &str| super::get(u, t, true).map(|(r, _)| r);
            let a = get(&format!("http://{addr}/x?y=1")).expect("first");
            assert_eq!((a.status, a.body.as_str(), a.header("x-a")), (200, "hello", Some("b")));
            let b = get(&format!("http://{addr}/x")).expect("second, same connection");
            assert_eq!((b.status, b.body.as_str(), b.header("Retry-After")), (429, "abcdefg", Some("60")));
            let c = get(&format!("http://{addr}?q")).expect("third, same connection");
            assert_eq!((c.status, c.body.as_str()), (401, ""));
        }

        /// Each chunk's arrival is the time of the read that completed it: a chunk sent 200 ms
        /// after the first comes 200 ms later, and the lengths are the decoded body's.
        #[test]
        fn pieces_are_timed_as_they_come() {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = l.local_addr().expect("addr").to_string();
            std::thread::spawn(move || {
                let (mut s, _) = l.accept().expect("accept");
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).expect("read");
                assert!(String::from_utf8_lossy(&buf[..n]).contains("\r\nAccept: text/event-stream\r\n"));
                s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n").expect("write");
                std::thread::sleep(std::time::Duration::from_millis(100));
                s.write_all(b"5\r\nde").expect("write");
                std::thread::sleep(std::time::Duration::from_millis(100));
                s.write_all(b"fgh\r\n0\r\n\r\n").expect("write");
            });
            let (r, arrivals) =
                super::super::get_pieces(&format!("http://{addr}/s"), "text/event-stream", 5).expect("answer");
            assert_eq!(r.body, "abcdefgh");
            assert_eq!(arrivals.iter().map(|a| a.0).collect::<Vec<_>>(), [3, 8]);
            let gap_ms = (arrivals[1].1 - arrivals[0].1) as f64 / 1000.0;
            assert!((190.0..400.0).contains(&gap_ms), "{gap_ms} ms between the chunks");
            assert!(arrivals[1].1 <= r.done_us);
        }

        #[test]
        fn a_closed_idle_connection_is_not_reused_and_time_runs_out() {
            let addr = serve(vec![b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"]);
            let t = std::time::Duration::from_secs(5);
            assert_eq!(super::get(&format!("http://{addr}/"), t, false).expect("first").1, b"ok");
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(super::get(&format!("http://{addr}/"), t, true).is_err(), "no server any more");
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = l.local_addr().expect("addr").to_string();
            let started = std::time::Instant::now();
            let r = super::get(&format!("http://{addr}/"), std::time::Duration::from_millis(300), true);
            assert_eq!(r.err().as_deref(), Some("timed out"));
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
            drop(l);
        }
    }
}
