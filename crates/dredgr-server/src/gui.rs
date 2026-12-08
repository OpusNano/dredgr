//! The GUI (`gui/`; its budgets are checked by `tools/gui/check.sh`) served by dredgr itself.
//! `build.rs` gzips every file into the binary; only `api::handle`'s 404 arm comes here,
//! so the feed, grab and native API paths do no extra work.
//!
//! - `{base}/` is `index.html`: `no-cache` with an ETag (one a representation), so a new dredgr's
//!   GUI is seen at the next load. Its assets are under `{base}/ui/<hash>/` (the hash of every
//!   GUI file, `build.rs`), cached for a year as immutable; another hash is 404, never another
//!   build's file under a name a browser may keep forever.
//! - The bare URL base (`/base`) is sent to `/base/` (308): the GUI's relative URLs (its assets,
//!   `dredgr/v1/`) hold under any URL base from there, so the base is never written into it.
//!   `{base}/login` (Prowlarr's sign-in page, a bookmark) is sent to `{base}/` too (302).
//! - An indexer's bare path, `{base}/<id>` and `{base}/<id>/` (a client's connection test asks
//!   it before `/<id>/api`; Prowlarr answers its web UI there): signed out where sign-in
//!   is required, Prowlarr's 302 to `{base}/login?returnUrl=<the path>` (401 with that
//!   `Location` to a browser's background request, [`background`]); else `/<id>` is the
//!   index page as `{base}/` and `/<id>/` is sent to `{base}/` (302): from one level down the
//!   GUI's relative URLs would miss, and the CSP's `base-uri 'none'` rules out a `<base>`.
//! - gzip when the client takes it (Vary), else the file through dredgr's own inflate: only the
//!   gzipped bytes are in the binary.
//! - Every answer carries the GUI's headers ([`HEADERS`]); only GET and HEAD, anything else is
//!   404.

use crate::api::{Answer, Reply};
use bytes::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, HeaderValue, IF_NONE_MATCH, LOCATION, VARY};
use hyper::{Method, Request, Response, StatusCode};

/// One GUI file as built in: its path from `gui/`, content type, gzip member and length.
pub struct Static {
    pub path: &'static str,
    pub kind: &'static str,
    pub gz: &'static [u8],
    pub len: u32,
}

mod built {
    use super::Static;
    include!(concat!(env!("OUT_DIR"), "/gui.rs"));
}
pub use built::{ASSETS, HASH, INDEX};

/// The GUI's CSP: nothing from another site, no inline script or style,
/// images also as `data:` (captchas); `base-uri` and `form-action` are not covered by
/// `default-src`. With it: no sniffing, no referrer (the URL holds searches; never to a tracker),
/// the opener policy (tracker pages opened from Search).
pub const HEADERS: [(&str, &str); 4] = [
    (
        "content-security-policy",
        "default-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
];

/// A hashed asset's cache life: a year, never revalidated.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// Whether `req` is a browser's background request, which Prowlarr (3.0.2 and later, as ASP.NET
/// Core tells one) answers 401 where it sends other requests to its sign-in page: the values of
/// `X-Requested-With` in the query (its name decoded, in any case), or those in the headers,
/// joined with `,`, are exactly `XMLHttpRequest` (a repeated one is not; recorded by `cargo xt
/// compare barepaths`).
fn background<B>(req: &Request<B>) -> bool {
    const XHR: &str = "XMLHttpRequest";
    let query: Vec<String> = req
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            crate::api::form_decode(k).eq_ignore_ascii_case("x-requested-with").then(|| crate::api::form_decode(v))
        })
        .collect();
    let header: Vec<&[u8]> = req.headers().get_all("x-requested-with").iter().map(HeaderValue::as_bytes).collect();
    query.join(",") == XHR || header.join(&b","[..]) == XHR.as_bytes()
}

/// The answer to `path` (after the URL base) when no other route took it; `sign_in` tells
/// whether the request must sign in before a page (asked only for an indexer's bare path).
pub fn serve<B>(req: &Request<B>, url_base: &str, mut path: &str, sign_in: impl FnOnce() -> bool) -> Answer {
    let empty = |status| {
        let mut r = Response::new(Reply::whole(Bytes::new()));
        *r.status_mut() = status;
        r
    };
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return empty(StatusCode::NOT_FOUND);
    }
    if path.is_empty() {
        let to = match req.uri().query() {
            Some(q) => format!("{url_base}/?{q}"),
            None => format!("{url_base}/"),
        };
        let mut r = empty(StatusCode::PERMANENT_REDIRECT);
        if let Ok(v) = HeaderValue::from_str(&to) {
            r.headers_mut().insert(LOCATION, v);
        }
        return r;
    }
    if let Some(slash) = bare_indexer(path) {
        let to = if sign_in() {
            let back = match req.uri().query() {
                Some(q) => format!("{url_base}{path}?{q}"),
                None => format!("{url_base}{path}"),
            };
            let status = if background(req) { StatusCode::UNAUTHORIZED } else { StatusCode::FOUND };
            Some((status, format!("{url_base}/login?returnUrl={}", escape(&back))))
        } else {
            slash.then(|| (StatusCode::FOUND, format!("{url_base}/")))
        };
        match to {
            Some((status, to)) => {
                let mut r = empty(status);
                if let Ok(v) = HeaderValue::from_str(&to) {
                    r.headers_mut().insert(LOCATION, v);
                }
                return r;
            }
            None => path = "/",
        }
    }
    if path == "/login" || path == "/login/" {
        let mut r = empty(StatusCode::FOUND);
        if let Ok(v) = HeaderValue::from_str(&format!("{url_base}/")) {
            r.headers_mut().insert(LOCATION, v);
        }
        return r;
    }
    let gzip = accepts_gzip(req.headers());
    if path == "/" {
        let tag = if gzip { format!("\"{HASH}-gz\"") } else { format!("\"{HASH}\"") };
        let fresh = none_match(req.headers(), &tag);
        let mut r = if fresh { empty(StatusCode::NOT_MODIFIED) } else { file(&INDEX, gzip) };
        let h = r.headers_mut();
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.insert(ETAG, HeaderValue::from_str(&tag).expect("a hex tag"));
        if fresh {
            gui_headers(&mut r);
        }
        return r;
    }
    let found = path
        .strip_prefix("/ui/")
        .and_then(|rest| rest.split_once('/'))
        .filter(|(hash, _)| *hash == HASH)
        .and_then(|(_, name)| ASSETS.binary_search_by(|f| f.path.cmp(name)).ok());
    match found {
        Some(i) => {
            let mut r = file(&ASSETS[i], gzip);
            r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
            r
        }
        None => empty(StatusCode::NOT_FOUND),
    }
}

/// Whether `path` is an indexer's bare path, `/<id>` or `/<id>/` (then `true`).
fn bare_indexer(path: &str) -> Option<bool> {
    let rest = path.strip_prefix('/')?;
    let (id, slash) = match rest.strip_suffix('/') {
        Some(id) => (id, true),
        None => (rest, false),
    };
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(slash)
}

/// `text` as a query value: every byte but the unreserved ones percent-encoded (Prowlarr's
/// `returnUrl=%2F1%3Ft%3Dcaps`).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `f` gzipped, or inflated for a client that does not take gzip.
fn file(f: &'static Static, gzip: bool) -> Answer {
    let body = if gzip {
        Bytes::from_static(f.gz)
    } else {
        match crate::decode::inflate_raw(&f.gz[10..f.gz.len() - 8], f.len as usize) {
            Ok(data) => Bytes::from(data),
            Err(_) => {
                let mut r = Response::new(Reply::whole(Bytes::new()));
                *r.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                return r;
            }
        }
    };
    let mut r = Response::new(Reply::whole(body));
    let h = r.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(f.kind));
    h.insert(VARY, HeaderValue::from_static("accept-encoding"));
    if gzip {
        h.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    gui_headers(&mut r);
    r
}

fn gui_headers(r: &mut Answer) {
    for (k, v) in HEADERS {
        r.headers_mut().insert(k, HeaderValue::from_static(v));
    }
}

/// Whether a request takes a gzipped answer (also the native API's).
pub(crate) fn accepts_gzip(headers: &hyper::HeaderMap) -> bool {
    headers.get_all(hyper::header::ACCEPT_ENCODING).iter().any(|v| v.to_str().is_ok_and(takes_gzip))
}

/// Whether a request's `If-None-Match` names `tag`: the answer is a 304.
pub(crate) fn none_match(headers: &hyper::HeaderMap, tag: &str) -> bool {
    headers.get_all(IF_NONE_MATCH).iter().any(|v| v.to_str().is_ok_and(|v| matches(v, tag)))
}

/// Whether an `Accept-Encoding` value takes gzip (RFC 9110 12.5.3): `gzip`, `x-gzip` or `*`,
/// unless its `q` is 0.
fn takes_gzip(value: &str) -> bool {
    value.split(',').any(|item| {
        let mut parts = item.split(';');
        let name = parts.next().unwrap_or("").trim();
        let coding = ["gzip", "x-gzip", "*"].iter().any(|c| name.eq_ignore_ascii_case(c));
        let q = parts
            .filter_map(|p| p.trim().strip_prefix("q=").or_else(|| p.trim().strip_prefix("Q=")))
            .find_map(|q| q.trim().parse::<f32>().ok());
        coding && q.is_none_or(|q| q > 0.0)
    })
}

/// Whether an `If-None-Match` value names `tag` (weak comparison, RFC 9110 13.1.2), or is `*`.
fn matches(value: &str, tag: &str) -> bool {
    value.trim() == "*" || value.split(',').any(|t| t.trim().trim_start_matches("W/") == tag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Snapshot, State, handle};
    use crate::store::Current;
    use std::sync::Arc;

    fn state(url_base: &str) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: url_base.into(),
            deadline: std::time::Duration::from_secs(10).into(),
            config: Current::new(Snapshot { indexers: Default::default() }),
            hosts: crate::transport::HostQueue::default(),
            zone: crate::tz::LocalZone::utc(),
            links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    async fn get(
        state: &Arc<State>,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, hyper::HeaderMap, Vec<u8>) {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let r = handle(Arc::clone(state), b.body(http_body_util::Empty::<Bytes>::new()).unwrap()).await;
        let (parts, body) = r.into_parts();
        let body = match body {
            Reply::Whole(b) => b.map(|b| b.to_vec()).unwrap_or_default(),
            other => panic!("not whole: {other:?}"),
        };
        (parts.status, parts.headers, body)
    }

    fn gunzip(gz: &[u8]) -> Vec<u8> {
        let mut h = Vec::new();
        h.push(("content-encoding".to_string(), "gzip".to_string()));
        crate::decode::decode(&mut h, gz.to_vec(), 8 << 20).expect("a whole gzip member, its CRC and length right")
    }

    fn assert_gui_headers(h: &hyper::HeaderMap) {
        for (k, v) in HEADERS {
            assert_eq!(h.get(k).and_then(|v| v.to_str().ok()), Some(v), "{k}");
        }
    }

    /// Every file of `gui/` is built in, whole: gzipped as served, and inflated to the file as
    /// written (index.html apart: its rewrite is checked below).
    #[test]
    fn every_gui_file_is_built_in() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../gui");
        fn walk(dir: &std::path::Path, rel: &str, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().into_string().unwrap();
                if name.starts_with('.') {
                    continue;
                }
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), &format!("{rel}{name}/"), out);
                } else if name != "index.html" || !rel.is_empty() {
                    out.push(format!("{rel}{name}"));
                }
            }
        }
        let mut names = Vec::new();
        walk(std::path::Path::new(dir), "", &mut names);
        names.sort();
        assert_eq!(ASSETS.iter().map(|f| f.path).collect::<Vec<_>>(), names);
        for f in &ASSETS {
            let data = gunzip(f.gz);
            assert_eq!(data, std::fs::read(format!("{dir}/{}", f.path)).unwrap(), "{}", f.path);
            assert_eq!(data.len(), f.len as usize);
            assert_eq!(crate::decode::inflate_raw(&f.gz[10..f.gz.len() - 8], f.len as usize).unwrap(), data);
        }
        assert_eq!(HASH.len(), 16);
    }

    /// index.html points at the hashed assets; nothing else of it changed.
    #[test]
    fn index_points_at_the_hashed_assets() {
        let built = String::from_utf8(gunzip(INDEX.gz)).unwrap();
        let written = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../gui/index.html")).unwrap();
        let prefix = format!("ui/{HASH}/");
        assert!(built.contains(&format!("<script type=\"module\" src=\"{prefix}main.js\">")), "{built}");
        assert!(built.contains(&format!("href=\"{prefix}tokens.css\"")));
        assert!(built.contains("href=\"dredgr/v1/openapi.json\""), "the API's link left as it is");
        assert_eq!(built.replace(&prefix, ""), written);
    }

    #[tokio::test]
    async fn index_gzipped_and_identity_with_an_etag_each() {
        let s = state("");
        let (st, h, body) = get(&s, "GET", "/", &[("accept-encoding", "gzip, deflate, br")]).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(h["content-encoding"], "gzip");
        assert_eq!(h["content-type"], "text/html; charset=utf-8");
        assert_eq!(h["cache-control"], "no-cache");
        assert_eq!(h["vary"], "accept-encoding");
        assert_gui_headers(&h);
        let gz_tag = h["etag"].to_str().unwrap().to_string();
        assert_eq!(gz_tag, format!("\"{HASH}-gz\""));
        let page = gunzip(&body);

        let (st, h, plain) = get(&s, "GET", "/", &[]).await;
        assert_eq!(st, StatusCode::OK);
        assert!(h.get("content-encoding").is_none());
        assert_eq!(plain, page, "identity is the gzipped page inflated");
        let tag = h["etag"].to_str().unwrap().to_string();
        assert_ne!(tag, gz_tag, "an ETag a representation");
        assert_gui_headers(&h);

        let (_, h, _) = get(&s, "GET", "/", &[("accept-encoding", "gzip;q=0, identity")]).await;
        assert!(h.get("content-encoding").is_none());
        let (_, h, _) = get(&s, "GET", "/", &[("accept-encoding", "*")]).await;
        assert_eq!(h["content-encoding"], "gzip");

        for inm in [gz_tag.clone(), format!("\"x\", W/{gz_tag}"), "*".to_string()] {
            let (st, h, body) = get(&s, "GET", "/", &[("accept-encoding", "gzip"), ("if-none-match", &inm)]).await;
            assert_eq!(st, StatusCode::NOT_MODIFIED, "{inm}");
            assert!(body.is_empty());
            assert_eq!(h["etag"], gz_tag.as_str());
            assert_eq!(h["cache-control"], "no-cache");
            assert_gui_headers(&h);
        }
        let (st, _, _) = get(&s, "GET", "/", &[("if-none-match", &gz_tag)]).await;
        assert_eq!(st, StatusCode::OK, "the gzip tag does not match the identity page");
        let (st, _, _) = get(&s, "GET", "/", &[("if-none-match", &tag)]).await;
        assert_eq!(st, StatusCode::NOT_MODIFIED);

        let (st, h, _) = get(&s, "HEAD", "/", &[("accept-encoding", "gzip")]).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(h["etag"], gz_tag.as_str());
    }

    #[tokio::test]
    async fn hashed_assets_are_immutable_and_other_hashes_404() {
        let s = state("");
        let (st, h, body) = get(&s, "GET", &format!("/ui/{HASH}/main.js"), &[("accept-encoding", "gzip")]).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(h["cache-control"], IMMUTABLE);
        assert_eq!(h["content-type"], "text/javascript; charset=utf-8");
        assert_eq!(h["content-encoding"], "gzip");
        assert_gui_headers(&h);
        assert!(h.get("etag").is_none());
        assert_eq!(gunzip(&body), std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../gui/main.js")).unwrap());
        let (st, h, body) = get(&s, "GET", &format!("/ui/{HASH}/screens/indexers.js"), &[]).await;
        assert_eq!(st, StatusCode::OK);
        assert!(h.get("content-encoding").is_none());
        assert_eq!(body, std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../gui/screens/indexers.js")).unwrap());
        let (_, h, _) = get(&s, "GET", &format!("/ui/{HASH}/icon.svg"), &[]).await;
        assert_eq!(h["content-type"], "image/svg+xml");
        for path in [
            "/ui/0000000000000000/main.js".to_string(),
            format!("/ui/{HASH}/nothing.js"),
            format!("/ui/{HASH}/"),
            format!("/ui/{HASH}"),
            format!("/ui/{HASH}/index.html"),
            "/main.js".to_string(),
            "/index.html".to_string(),
            format!("/ui/{HASH}/../main.js"),
        ] {
            let (st, _, body) = get(&s, "GET", &path, &[("accept-encoding", "gzip")]).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
            assert!(body.is_empty());
        }
        for method in ["POST", "PUT", "DELETE"] {
            let (st, _, _) = get(&s, method, "/", &[]).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{method}");
        }
    }

    /// An indexer's bare path is the GUI (issue #2): `/<id>` its index page, `/<id>/`
    /// sent to it; signed out where sign-in is required, Prowlarr's 302 to its sign-in page.
    /// Prowlarr's recorded answers: xtask `compare_barepaths::replay`.
    #[tokio::test]
    async fn bare_indexer_paths_are_the_gui() {
        for base in ["", "/prowlarr"] {
            let s = state(base);
            let (_, _, index) = get(&s, "GET", &format!("{base}/"), &[]).await;
            for method in ["GET", "HEAD"] {
                for path in ["/3", "/3?t=caps", "/999999"] {
                    let (st, h, body) = get(&s, method, &format!("{base}{path}"), &[]).await;
                    assert_eq!((st, &body), (StatusCode::OK, &index), "{method} {base}{path}");
                    assert_eq!(h["content-type"], INDEX.kind);
                    assert_gui_headers(&h);
                }
                let (st, h, _) = get(&s, method, &format!("{base}/3/"), &[]).await;
                assert_eq!(
                    (st, h["location"].to_str().unwrap()),
                    (StatusCode::FOUND, format!("{base}/").as_str()),
                    "{method} {base}/3/"
                );
                for path in ["/3x", "/x3", "/3//", "/3/x", "/-3", "//3"] {
                    let (st, _, _) = get(&s, method, &format!("{base}{path}"), &[]).await;
                    assert_eq!(st, StatusCode::NOT_FOUND, "{method} {base}{path}");
                }
            }
            let (st, _, _) = get(&s, "POST", &format!("{base}/3"), &[]).await;
            assert_eq!(st, StatusCode::NOT_FOUND);
            let (st, h, _) = get(&s, "GET", &format!("{base}/3/api?t=caps"), &[]).await;
            assert!(
                st != StatusCode::OK && st != StatusCode::FOUND && !h.contains_key("content-security-policy"),
                "{st}"
            );
        }
        let s = state("/prowlarr");
        s.system.settings.lock().unwrap().values.authentication_method = crate::auth::Method::Forms;
        s.system.auth.set(Some(crate::auth::User {
            username: "u".into(),
            hash: Arc::new(crate::auth::Hash::new("p").unwrap()),
        }));
        for (path, to) in [
            ("/prowlarr/3", "/prowlarr/login?returnUrl=%2Fprowlarr%2F3"),
            ("/prowlarr/3/", "/prowlarr/login?returnUrl=%2Fprowlarr%2F3%2F"),
            ("/prowlarr/3?t=caps&q=a b", "/prowlarr/login?returnUrl=%2Fprowlarr%2F3%3Ft%3Dcaps%26q%3Da%20b"),
        ] {
            for method in ["GET", "HEAD"] {
                let (st, h, body) = get(&s, method, &path.replace(' ', "%20"), &[]).await;
                assert_eq!(
                    (st, h["location"].to_str().unwrap(), body.len()),
                    (StatusCode::FOUND, to.replace("a%20b", "a%2520b").as_str(), 0),
                    "{method} {path}"
                );
            }
        }
        let (st, _, _) = get(&s, "GET", "/prowlarr/3", &[("x-api-key", "k")]).await;
        assert_eq!(st, StatusCode::OK, "signed in with the API key: the page");
        let (st, _, _) = get(&s, "GET", "/prowlarr/", &[]).await;
        assert_eq!(st, StatusCode::OK, "the GUI's own address stays the GUI");
    }

    #[tokio::test]
    async fn the_url_base_is_honoured() {
        let s = state("/prowlarr");
        let (st, h, _) = get(&s, "GET", "/prowlarr", &[]).await;
        assert_eq!(st, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(h["location"], "/prowlarr/");
        let (st, h, _) = get(&s, "GET", "/prowlarr?x=1", &[]).await;
        assert_eq!(st, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(h["location"], "/prowlarr/?x=1");
        let (st, h, _) = get(&s, "GET", "/prowlarr/", &[("accept-encoding", "gzip")]).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(h["content-encoding"], "gzip");
        let (st, _, _) = get(&s, "GET", &format!("/prowlarr/ui/{HASH}/app.css"), &[]).await;
        assert_eq!(st, StatusCode::OK);
        for path in ["/", "/prowlarrx", "/prowlarrx/", &format!("/ui/{HASH}/app.css")] {
            let (st, _, _) = get(&s, "GET", path, &[]).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
        }
        for path in ["/prowlarr/login", "/prowlarr/login/", "/prowlarr/login?returnUrl=%2Findexers"] {
            let (st, h, _) = get(&s, "GET", path, &[]).await;
            assert_eq!((st, &h["location"]), (StatusCode::FOUND, &HeaderValue::from_static("/prowlarr/")), "{path}");
        }
        for path in ["/login", "/prowlarr/loginx", "/prowlarr/login/x"] {
            let (st, _, _) = get(&s, "GET", path, &[]).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
        }
        let (st, _, _) = get(&s, "POST", "/prowlarr/login", &[]).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _, body) = get(&s, "GET", "/prowlarr/ping", &[]).await;
        assert_eq!((st, body.as_slice()), (StatusCode::OK, &b"{\"status\":\"OK\"}"[..]));
    }

    #[test]
    fn accept_encoding_and_if_none_match() {
        assert!(takes_gzip("gzip"));
        assert!(takes_gzip("br, GZIP;q=0.5"));
        assert!(takes_gzip("x-gzip"));
        assert!(!takes_gzip("gzip;q=0"));
        assert!(!takes_gzip("gzip; q=0.0, br"));
        assert!(!takes_gzip("identity, deflate"));
        assert!(!takes_gzip(""));
        assert!(matches("\"a\"", "\"a\""));
        assert!(matches("W/\"a\"", "\"a\""));
        assert!(!matches("\"ab\"", "\"a\""));
    }
}
