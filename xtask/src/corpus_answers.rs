//! Whether the mock still gives a corpus record's requests the answers Prowlarr got: the record
//! keeps a digest of every answer in full; the run sends the recorded requests to the mock it
//! has now, byte for byte, and reuses the record when the mock logs each of them as recorded
//! and answers it byte-identically. Prowlarr's requests depend only on what it is sent and
//! answered, so equal answers to its own requests mean it would ask and
//! answer the same again. A change to the mock's source re-asks only the definitions whose
//! answers it changes.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::Value;

use crate::corpus_search::{answer_digest, request_of, site_log};

/// The digest of a record part's answers: each case's name and its answers' digests, in order.
pub(crate) fn digest<'a>(cases: impl IntoIterator<Item = (&'a str, &'a [String])>) -> String {
    let mut i = crate::corpus::Inputs::new();
    for (case, answers) in cases {
        i.add("case", case.as_bytes());
        for a in answers {
            i.add("answer", a.as_bytes());
        }
    }
    i.digest()
}

/// Sends every request of `cases` (a record's cases, each with its `upstream`) to `site` at
/// `authority` again, in order, and returns the digest of the answers the mock gave them; or
/// why they cannot stand for Prowlarr's (a request the mock logged otherwise than recorded, one
/// that cannot be sent again as it was).
pub(crate) fn replay(site: &str, authority: &str, cases: &[Value]) -> Result<String, String> {
    let before = site_log(site).len();
    let mut recorded: Vec<&Value> = Vec::new();
    for c in cases {
        for u in c["upstream"].as_array().ok_or("a case without `upstream`")? {
            send(authority, &raw_request(authority, u)?)?;
            recorded.push(u);
        }
    }
    let log = site_log(site);
    let new = log.get(before..).unwrap_or_default();
    if new.len() != recorded.len() {
        return Err(format!("the mock logged {} of {} requests sent again", new.len(), recorded.len()));
    }
    for (n, (logged, was)) in new.iter().zip(&recorded).enumerate() {
        let now = request_of(logged);
        let then = request_of_recorded(was);
        if now != then {
            return Err(format!("request {n} is logged as {now} now, recorded as {then}"));
        }
    }
    let answers: Vec<String> = new.iter().map(answer_digest).collect();
    let mut at = 0;
    let mut parts: Vec<(&str, &[String])> = Vec::new();
    for c in cases {
        let n = c["upstream"].as_array().map_or(0, Vec::len);
        parts.push((c["case"].as_str().unwrap_or_default(), &answers[at..at + n]));
        at += n;
    }
    Ok(digest(parts))
}

/// A recorded upstream entry's request, in [`request_of`]'s form.
fn request_of_recorded(u: &Value) -> Value {
    serde_json::json!({"method": u["method"], "uri": u["uri"], "body": u["body"], "headers": u["headers"]})
}

/// The bytes of a recorded request as its client sent them: the request line, `host` (which
/// the record leaves out: the site's own authority, as the record's `url` gives it), the
/// recorded headers in their order and the body. A request whose body was framed by chunks
/// cannot be told apart from its logged form, so it is refused.
pub(crate) fn raw_request(authority: &str, u: &Value) -> Result<Vec<u8>, String> {
    let method = u["method"].as_str().ok_or("no method")?;
    let uri = u["uri"].as_str().ok_or("no uri")?;
    let mut out = format!("{method} {uri} HTTP/1.1\r\nhost: {authority}\r\n").into_bytes();
    for kv in u["headers"].as_array().ok_or("no headers")? {
        let (k, v) = (kv[0].as_str().ok_or("a header name")?, kv[1].as_str().ok_or("a header value")?);
        if k.eq_ignore_ascii_case("transfer-encoding") {
            return Err(format!("{method} {uri}: a body in chunks"));
        }
        out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&crate::compare::golden_body_bytes(&u["body"]));
    Ok(out)
}

/// One request on a connection of its own, read up to the end of the answer (the mock logs an
/// answer before it sends it).
fn send(authority: &str, request: &[u8]) -> Result<(), String> {
    let mut s = TcpStream::connect(authority).map_err(|e| format!("{authority}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    s.write_all(request).map_err(|e| format!("{authority}: {e}"))?;
    let mut got = Vec::new();
    let mut buf = [0u8; 16384];
    let head_end = loop {
        if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = s.read(&mut buf).map_err(|e| format!("{authority}: {e}"))?;
        if n == 0 {
            return Err(format!("{authority}: closed before an answer"));
        }
        got.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&got[..head_end]).to_ascii_lowercase();
    let head_only = request.starts_with(b"HEAD ")
        || head.starts_with("http/1.1 1")
        || head.starts_with("http/1.1 204")
        || head.starts_with("http/1.1 304");
    let length =
        head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok());
    if let (false, Some(length)) = (head_only, length) {
        while got.len() < head_end + length {
            let n = s.read(&mut buf).map_err(|e| format!("{authority}: {e}"))?;
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A recorded request goes out as it came in: `host` first, the headers in their order, the
    /// body's bytes (a legacy-encoded one too).
    #[test]
    fn a_recorded_request_is_sent_as_it_came() {
        let u = json!({"method": "POST", "uri": "/login.php?x=1", "headers": [["user-agent", "UA"], ["content-length", "3"], ["cookie", "a=1; b=2"]], "body": {"latin1": "a\u{e9}b"}, "status": 200});
        let raw = raw_request("127.10.1.2:18100", &u).unwrap();
        assert_eq!(raw, b"POST /login.php?x=1 HTTP/1.1\r\nhost: 127.10.1.2:18100\r\nuser-agent: UA\r\ncontent-length: 3\r\ncookie: a=1; b=2\r\n\r\na\xe9b".to_vec());
        let mut chunked = u.clone();
        chunked["headers"] = json!([["transfer-encoding", "chunked"]]);
        assert!(raw_request("h:1", &chunked).is_err());
    }

    /// The digest covers every case's name and every answer in its place.
    #[test]
    fn the_digest_follows_each_answer_and_its_case() {
        let (a, b) = (["1".to_string(), "2".to_string()], ["3".to_string()]);
        let base = digest([("rss", &a[..]), ("search", &b[..])]);
        assert_eq!(base, digest([("rss", &a[..]), ("search", &b[..])]));
        assert_ne!(base, digest([("rss", &b[..]), ("search", &a[..])]));
        assert_ne!(base, digest([("rss", &a[..]), ("tv", &b[..])]));
        let moved = ["1".to_string()];
        let rest = ["2".to_string(), "3".to_string()];
        assert_ne!(base, digest([("rss", &moved[..]), ("search", &rest[..])]), "an answer moved to the next case");
    }

    /// An answer's digest changes with its status, any header and its body, and ignores what
    /// the log says about the request.
    #[test]
    fn an_answer_digest_covers_the_whole_answer() {
        let e = json!({"seq": 1, "method": "GET", "uri": "/", "status": 200, "resp_headers": [["content-type", "text/html"], ["x-a", "1"]], "resp_body": "<p>"});
        let d = answer_digest(&e);
        let mut other = e.clone();
        other["seq"] = json!(9);
        other["uri"] = json!("/x");
        assert_eq!(answer_digest(&other), d);
        for (k, v) in [
            ("status", json!(302)),
            ("resp_headers", json!([["content-type", "text/html"], ["x-a", "2"]])),
            ("resp_body", json!("<p> ")),
            ("resp_body_latin1", json!(true)),
        ] {
            let mut changed = e.clone();
            changed[k] = v;
            assert_ne!(answer_digest(&changed), d, "{k}");
        }
    }

    /// Reading an answer: up to the end of its body by `content-length`, the head alone for a
    /// `HEAD`.
    #[test]
    fn send_reads_the_whole_answer() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).unwrap();
                asked.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nab").unwrap();
                std::thread::sleep(Duration::from_millis(50));
                let _ = s.write_all(b"cde");
            }
            asked
        });
        send(&addr, b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
        send(&addr, b"HEAD / HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
        let asked = server.join().unwrap();
        assert!(asked[0].starts_with("GET / ") && asked[1].starts_with("HEAD / "));
    }
}
