//! A grab through a definition's `download` block: the `before` request, the link's page,
//! its `selectors` or `infohash`, and the file. What Prowlarr 2.7.0 does was recorded with the
//! download probes (`rig/defs/dredgrdl*.yml`, `cargo xtask login dl-`, goldens
//! `verify/golden/<prowlarr>/login/dl-*.json`):
//!
//! - Headers: the block's `headers` when it has any, else the search's, on every request of the
//!   block; no `Referer` but on `before`, which carries the download link as one.
//! - `before` goes first. Its path is rendered as written (not escaped as a search path is) and
//!   resolved against the site link, not the download link (`dl-before`: `thanks.php` from a
//!   link under `sub/`); `post` sends the inputs form-encoded as the body, anything else as the
//!   query. An answer of 400 or more fails the grab (`dl-before-500`, `dl-beforeget-abs`); a
//!   redirect is neither followed nor a failure (`dl-before-302`).
//! - `selectors` are tried in order on the link's page (or on `before`'s answer with
//!   `usebeforeresponse`, the page then not fetched: `dl-before-usebefore`); a selector that
//!   finds nothing, or an empty value, gives way to the next (`dl-sel-second`, `dl-sel-noattr`,
//!   `dl-sel-emptyhref`). A magnet link is the answer as it stands (`dl-sel-script`); any other
//!   value is resolved against the download link (`dl-sel-first`: `sub/get.php`) and fetched,
//!   and an answer that is not bencode gives way to the next selector (`dl-sel-test*`: 404, a web
//!   page, `text/plain` and `octet-stream` text were passed over; a redirect to a torrent, a
//!   torrent sent as `octet-stream` or `text/html`, and bencode without torrent metadata were
//!   taken). None left: the grab fails ("Download selectors didn't match", `dl-sel-none`,
//!   `dl-sel-404`).
//! - `infohash`: the hash (in upper case) and title read from the page (or `before`'s answer)
//!   make a magnet link with Prowlarr's trackers ([`magnet_link`]); without either, the link
//!   itself is the file (`dl-hash-notitle`, `dl-hash-nohash`: then a web page, the grab fails).
//! - Neither: the link itself, with the block's `method` (`post`: no body, `Content-Length: 0`,
//!   `dl-post`).
//! - Cookies: every request of the block carries the session's; cookies the block's own
//!   answers set go with no later request and are not kept, on a public site or a login one
//!   (`dl-sel-first`, `dl-login`). A POST answered 5xx is not asked again (`dl-before-500`,
//!   `dl-post-500`; the transport's rule).
//!
//! Where dredgr differs (`verify/EXPLAINED.toml`, `download-block-requests`): Prowlarr fetches the
//! link's page again for every selector it tries and asks for an accepted link twice (once to
//! check it, once for the file); dredgr fetches the page once and keeps the checked answer as
//! the file. The same releases, half the requests or fewer. A `before` path that already holds
//! a `?` gets its query after a `&` (Prowlarr appends it with no separator: `dl-beforeget-abs`).
//! On a login site whose page shows the session ended, dredgr logs in once and runs the block
//! again where Prowlarr fails the grab (`download-block-relogin`, `dl-login-away-*`).

use super::{Grabbed, Method, Request, Response, SearchError, SearchRun, State, is_web_page, uri_normalize};
use crate::definition::DownloadSelector;
use crate::filter::{self, Env};
use crate::html::{DOCUMENT, Document};
use crate::release;

/// Where a download block's grab stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    /// Waiting for `before`'s answer.
    Before,
    /// Waiting for the link's page.
    Page,
    /// Waiting for the answer to a link a selector found.
    Candidate,
    /// Waiting for the file at the link itself: the plain grab's rules ([`SearchRun::grab_answer`]).
    File,
    /// Logging in after the site turned the block away; the block starts again after it.
    Restart,
}

#[derive(Debug)]
pub(super) struct DownloadRun {
    pub(super) phase: Phase,
    /// `before`'s answer, as text.
    before: Option<String>,
    /// The link's page, as text, once fetched.
    page: Option<String>,
    /// The next selector to try.
    next: usize,
    /// Whether the page showed no session (see [`SearchRun::download_answer`]).
    page_away: bool,
}

/// The parts of the download link that `.DownloadUri` names, as .NET's `Uri` gives them.
#[derive(Debug)]
pub(super) struct DownloadUri {
    absolute: String,
    path: String,
    path_and_query: String,
    scheme: String,
    host: String,
    port: String,
    /// The query's parameters decoded; a name given twice holds its values joined by `,`
    /// (`HttpUtility.ParseQueryString`; assumed, no probe).
    query: Vec<(String, String)>,
}

impl DownloadUri {
    pub(super) fn new(link: &str) -> DownloadUri {
        let absolute = uri_normalize(link);
        let (scheme, rest) = absolute.split_once("://").unwrap_or(("", &absolute));
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = match host_port.rfind(':') {
            Some(i) if !host_port[i..].contains(']') => (&host_port[..i], host_port[i + 1..].to_string()),
            _ => (
                host_port,
                match scheme.to_ascii_lowercase().as_str() {
                    "http" => "80".into(),
                    "https" => "443".into(),
                    _ => "-1".into(),
                },
            ),
        };
        let tail = &rest[authority_end..];
        let tail = &tail[..tail.find('#').unwrap_or(tail.len())];
        let path = &tail[..tail.find('?').unwrap_or(tail.len())];
        let path = if path.is_empty() { "/" } else { path };
        let query_text = tail.split_once('?').map_or("", |(_, q)| q);
        let mut query: Vec<(String, String)> = Vec::new();
        for pair in query_text.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or(("", pair));
            let (k, v) = (filter::url_decode(k).into_owned(), filter::url_decode(v).into_owned());
            match query.iter_mut().find(|(name, _)| *name == k) {
                Some((_, all)) => {
                    all.push(',');
                    all.push_str(&v);
                }
                None => query.push((k, v)),
            }
        }
        DownloadUri {
            path_and_query: if query_text.is_empty() && !tail.contains('?') {
                path.to_string()
            } else {
                format!("{path}?{query_text}")
            },
            path: path.to_string(),
            scheme: scheme.to_ascii_lowercase(),
            host: host.to_ascii_lowercase(),
            port,
            query,
            absolute: absolute.clone(),
        }
    }

    pub(super) fn part(&self, name: &str) -> &str {
        match name {
            "AbsoluteUri" => &self.absolute,
            "AbsolutePath" => &self.path,
            "PathAndQuery" => &self.path_and_query,
            "Scheme" => &self.scheme,
            "Host" => &self.host,
            "Port" => &self.port,
            _ => "",
        }
    }

    pub(super) fn query(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// What a download block needs that dredgr does not do, if anything: `before.pathselector` and
/// `before.queryseparator` (no upstream definition has either; unprobed).
pub(super) fn unsupported(def: &crate::definition::Definition) -> Option<String> {
    let before = def.download.as_ref()?.before.as_ref()?;
    if before.path_selector.is_some() {
        return Some("download.before.pathselector".into());
    }
    if before.query_separator.is_some() {
        return Some("download.before.queryseparator".into());
    }
    if before.path.is_none() {
        return Some("download.before without a path".into());
    }
    None
}

/// The magnet link Prowlarr answers for a download block's `infohash` (observed, `dl-hash`,
/// `dl-hash-chars`): [`release::push_magnet`]'s link as .NET's `Uri` writes it, `%7e` as `~` and
/// the escapes of bytes above ASCII in upper case (the search flow's magnet keeps both as made,
/// observed). `` ` ^ | { } \ < > `` in a title are escaped (**Probe**).
pub fn magnet_link(hash: &str, title: &str) -> String {
    let mut made = String::new();
    release::push_magnet(hash, title, &mut made);
    let b = made.as_bytes();
    let mut out = String::with_capacity(made.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let esc = &made[i + 1..i + 3];
            if esc == "7e" {
                out.push('~');
            } else if esc.as_bytes()[0] >= b'8' {
                out.push('%');
                out.push_str(&esc.to_ascii_uppercase());
            } else {
                out.push('%');
                out.push_str(esc);
            }
            i += 3;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

/// Whether `body` is one bencoded value, a dictionary, and nothing after it: what Prowlarr's
/// check of a selected link accepts (observed: `d3:fooi1ee` was taken, `hello` was not).
/// **Probe**: bytes after the dictionary; a list or a string at the top.
pub fn is_bencode_dict(body: &[u8]) -> bool {
    body.first() == Some(&b'd') && bencode_value(body, 0, 0) == Some(body.len())
}

/// Whether `body` is a torrent file as Prowlarr's grab checks one (observed, `cargo xt compare
/// grabfail`): a bencoded dictionary holding an `info` dictionary (`d3:fooi1ee` was
/// refused: "did not contain BitTorrent info"; `hello` and an empty answer too). Bytes after the
/// dictionary are let through (assumed: a client reads the dictionary; refusing a real torrent
/// with a trailing line break would cost the user the release).
pub fn is_torrent(body: &[u8]) -> bool {
    if body.first() != Some(&b'd') {
        return false;
    }
    let mut i = 1;
    let mut info = false;
    while let Some(&c) = body.get(i) {
        if c == b'e' {
            return info;
        }
        if !c.is_ascii_digit() {
            return false;
        }
        let Some(key_end) = bencode_value(body, i, 1) else { return false };
        let key = body[i..key_end].splitn(2, |&b| b == b':').nth(1).unwrap_or_default();
        let Some(value_end) = bencode_value(body, key_end, 1) else { return false };
        if key == b"info" && body[key_end] == b'd' {
            info = true;
        }
        i = value_end;
    }
    false
}

/// The end of the bencoded value starting at `i`, if one is there whole (nesting deeper than 64
/// refused).
fn bencode_value(b: &[u8], mut i: usize, depth: u32) -> Option<usize> {
    if depth > 64 {
        return None;
    }
    match *b.get(i)? {
        b'i' => {
            i += 1;
            let start = i;
            if b.get(i) == Some(&b'-') {
                i += 1;
            }
            let digits = i;
            while b.get(i)?.is_ascii_digit() {
                i += 1;
            }
            (i > digits && b[i] == b'e' && i > start).then_some(i + 1)
        }
        b'l' | b'd' => {
            let dict = b[i] == b'd';
            i += 1;
            while *b.get(i)? != b'e' {
                if dict {
                    if !b[i].is_ascii_digit() {
                        return None;
                    }
                    i = bencode_value(b, i, depth + 1)?;
                }
                i = bencode_value(b, i, depth + 1)?;
            }
            Some(i + 1)
        }
        c if c.is_ascii_digit() => {
            let mut len: usize = 0;
            while b.get(i)?.is_ascii_digit() {
                len = len.checked_mul(10)?.checked_add(usize::from(b[i] - b'0'))?;
                i += 1;
            }
            if b[i] != b':' {
                return None;
            }
            let end = i.checked_add(1)?.checked_add(len)?;
            (end <= b.len()).then_some(end)
        }
        _ => None,
    }
}

impl SearchRun<'_> {
    /// The headers of every request of the download block: its own, else the search's.
    fn download_headers(&self) -> Result<Vec<(String, String)>, SearchError> {
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        if block.headers.is_empty() {
            return self.search_headers();
        }
        let mut headers = Vec::new();
        for (name, values) in &block.headers {
            for v in values {
                let mut value = self.render(v, &[])?;
                if name.eq_ignore_ascii_case("accept") {
                    value = super::accept_as_sent(&value);
                }
                headers.push((name.clone(), value));
            }
        }
        Ok(headers)
    }

    fn link(&self) -> &str {
        self.grab.as_deref().expect("a grab")
    }

    /// Send `req` next, in `phase`.
    fn download_send(&mut self, req: Request, phase: Phase) -> State {
        self.dl.as_mut().expect("a download run").phase = phase;
        self.requests.push(req);
        State::Next(self.requests.len() - 1)
    }

    /// The first request of a download block's grab.
    pub(super) fn download_start(&mut self) -> Result<State, SearchError> {
        if let Some(what) = unsupported(&self.compiled.definition) {
            return Err(SearchError::Unsupported(what));
        }
        self.dl =
            Some(Box::new(DownloadRun { phase: Phase::Before, before: None, page: None, next: 0, page_away: false }));
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        let Some(before) = &block.before else { return self.download_after_before() };
        let mut path = String::new();
        self.render_into(before.path.as_ref().expect("checked by `unsupported`"), &[], &mut path)?;
        let mut url = release::resolve_url(&self.config.sitelink, &path);
        let mut query = String::new();
        for (name, value) in before.inputs.iter() {
            let value = self.render(value, &[])?;
            if !query.is_empty() {
                query.push('&');
            }
            query.push_str(name);
            query.push('=');
            self.compiled.encoding.push_url_encoded(&value, &mut query);
        }
        let post = before.method.as_deref().is_some_and(|m| m.trim().eq_ignore_ascii_case("post"));
        let body = if post {
            Some(query)
        } else {
            if !query.is_empty() {
                url.push(if url.contains('?') { '&' } else { '?' });
                url.push_str(&query);
            }
            None
        };
        let url = uri_normalize(&url);
        let mut headers = self.download_headers()?;
        headers.push(("Referer".into(), self.link().to_string()));
        let method = if post { Method::Post } else { Method::Get };
        Ok(self.download_send(Request { method, url, headers, body }, Phase::Before))
    }

    /// After `before` (or without one): the page, a selector's link, or the link itself.
    fn download_after_before(&mut self) -> Result<State, SearchError> {
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        if let Some(infohash) = &block.infohash {
            if infohash.use_before_response {
                return self.download_infohash(None);
            }
            let req = self.link_request()?;
            return Ok(self.download_send(req, Phase::Page));
        }
        if !block.selectors.is_empty() {
            return self.download_next();
        }
        let req = self.link_request()?;
        Ok(self.download_send(req, Phase::File))
    }

    /// The download link itself, with the block's `method` (`post`: no body, no type, the
    /// transport's `Content-Length: 0`; observed with hdsky's shape, `dl-post`). With `selectors`
    /// or `infohash` the page is fetched with `method` too (**Probe**: no upstream
    /// definition has both).
    fn link_request(&self) -> Result<Request, SearchError> {
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        let post = block.method.as_deref().is_some_and(|m| m.trim().eq_ignore_ascii_case("post"));
        let headers = self.download_headers()?;
        Ok(if post {
            Request { method: Method::Post, url: self.link().to_string(), headers, body: None }
        } else {
            Request { method: Method::Get, url: self.link().to_string(), headers, body: None }
        })
    }

    /// An answer within a download block's grab, to request `i`.
    pub(super) fn download_answer(&mut self, i: usize, resp: Response) -> Result<State, SearchError> {
        let phase = self.dl.as_ref().expect("a download run").phase;
        match phase {
            Phase::File => self.grab_answer(i, resp),
            Phase::Restart => unreachable!("no request is sent while logging in"),
            Phase::Before => {
                // Not `Status`: the release's link was not asked, so a 404 here says nothing
                // of the release (Prowlarr: 500, `dl-beforeget-abs`).
                if resp.status >= 400 {
                    return Err(SearchError::Response(format!(
                        "the download block's `before` request: the site answered HTTP {}",
                        resp.status
                    )));
                }
                let text = self.text_of(&resp);
                self.dl.as_mut().expect("a download run").before = Some(text);
                self.download_after_before()
            }
            Phase::Page => {
                if let Some(next) = self.grab_redirect(i, &resp) {
                    return next;
                }
                let away = self.compiled.definition.login.is_some() && self.page_turned_away(&resp)?;
                let text = self.text_of(&resp);
                let dl = self.dl.as_mut().expect("a download run");
                dl.page = Some(text);
                dl.page_away = away;
                if self.compiled.definition.download.as_ref().is_some_and(|b| b.infohash.is_some()) {
                    return self.download_infohash(Some((i, resp)));
                }
                self.download_next()
            }
            Phase::Candidate => {
                if let Some(next) = self.grab_redirect(i, &resp) {
                    return next;
                }
                if (200..300).contains(&resp.status) && is_bencode_dict(&resp.body) {
                    if is_web_page(&resp) {
                        // Prowlarr took it, then failed the grab ("Download failed",
                        // `dl-sel-testhtmltorrent`).
                        return Err(SearchError::Response(format!(
                            "a web page where the file belongs (HTTP {})",
                            resp.status
                        )));
                    }
                    self.outcome.grabbed = Some(Grabbed::File(resp));
                    return Ok(State::Next(self.requests.len()));
                }
                self.download_next()
            }
        }
    }

    /// Whether the link's page (after any redirects) shows the site turned the grab away, by
    /// the plain grab's rule: a redirect not followed, 401 or 403, a page reached through
    /// a redirect, or one that fails the login's `test` selector.
    fn page_turned_away(&self, resp: &Response) -> Result<bool, SearchError> {
        Ok(match resp.status {
            300..=399 | 401 | 403 => true,
            200..=299 => self.hops > 0 || !self.page_passes_login_test(resp)?,
            _ => false,
        })
    }

    /// After the login [`Phase::Restart`] waited for: the block from the start.
    pub(super) fn download_restart(&mut self) -> Result<State, SearchError> {
        self.download_start()
    }

    /// An answer's body as text, in the definition's encoding (`Encoding::page`).
    fn text_of(&self, resp: &Response) -> String {
        self.compiled.encoding.page(&resp.body, resp.header("content-type")).into_owned()
    }

    /// The next selector that finds a link: a magnet ends the grab, any other link is fetched;
    /// the page first when the selector reads it and it has not been fetched.
    fn download_next(&mut self) -> Result<State, SearchError> {
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        loop {
            let dl = self.dl.as_ref().expect("a download run");
            let Some(sel) = block.selectors.get(dl.next) else {
                // The page showed no session: log in once and run the block again (
                // Prowlarr fails the grab, `dl-login-away-*`, as it fails a plain grab).
                if dl.page_away && !self.logged_in {
                    self.logged_in = true;
                    self.dl.as_mut().expect("a download run").phase = Phase::Restart;
                    return self.start_login(self.requests.len());
                }
                return Err(SearchError::NoLink(format!("download selectors didn't match for {}", self.link())));
            };
            let text = if sel.use_before_response { dl.before.as_deref() } else { dl.page.as_deref() };
            let Some(text) = text else {
                if sel.use_before_response {
                    // **Probe**: no definition has `usebeforeresponse` without `before`.
                    self.dl.as_mut().expect("a download run").next += 1;
                    continue;
                }
                let req = self.link_request()?;
                return Ok(self.download_send(req, Phase::Page));
            };
            let found = self.download_select(sel, text)?;
            self.dl.as_mut().expect("a download run").next += 1;
            let Some(value) = found else { continue };
            if value.len() > 7 && value[..7].eq_ignore_ascii_case("magnet:") {
                self.outcome.grabbed = Some(Grabbed::Magnet(value));
                return Ok(State::Next(self.requests.len()));
            }
            let url = uri_normalize(&release::resolve_url(self.link(), &value));
            let headers = self.download_headers()?;
            return Ok(self.download_send(Request { method: Method::Get, url, headers, body: None }, Phase::Candidate));
        }
    }

    /// What one selector finds in `text` (read as HTML): its attribute or text, trimmed, then
    /// its filters; `None` when it finds nothing or the value is empty.
    fn download_select(&self, sel: &DownloadSelector, text: &str) -> Result<Option<String>, SearchError> {
        let Some(s) = &sel.selector else { return Ok(None) };
        let css = self.css_selector(s, &[])?;
        let doc = Document::parse(text);
        let Some(el) = css.select_first(&doc, DOCUMENT) else { return Ok(None) };
        let value = match &sel.attribute {
            Some(a) => match doc.attr(el, a) {
                Some(v) => v.trim().to_string(),
                None => return Ok(None),
            },
            None => super::element_text(&doc, el),
        };
        let env = Env { ctx: &self.ctx(&[]), clock: self.clock, encoding: self.compiled.encoding };
        let mut value = value;
        for f in &sel.filters {
            let compiled = f
                .compiled
                .as_ref()
                .ok_or_else(|| SearchError::Definition(format!("filter {} did not compile", f.name)))?;
            value = compiled.apply(value, &env).map_err(|e| SearchError::Template(e.to_string()))?;
        }
        Ok((!value.trim().is_empty()).then_some(value))
    }

    /// `infohash`: a magnet link from the hash and title, or else the link itself as the file
    /// (the page's answer, `page`, when it was fetched: Prowlarr asks for it again).
    fn download_infohash(&mut self, page: Option<(usize, Response)>) -> Result<State, SearchError> {
        let block = self.compiled.definition.download.as_ref().expect("a download block");
        let infohash = block.infohash.as_ref().expect("an infohash block");
        let dl = self.dl.as_ref().expect("a download run");
        let text = if infohash.use_before_response { dl.before.as_deref() } else { dl.page.as_deref() };
        let read = |sel: Option<&DownloadSelector>| -> Result<Option<String>, SearchError> {
            match (sel, text) {
                (Some(sel), Some(text)) => self.download_select(sel, text),
                _ => Ok(None),
            }
        };
        let hash = read(infohash.hash.as_ref())?;
        let title = read(infohash.title.as_ref())?;
        if let (Some(hash), Some(title)) = (hash, title)
            && release::is_info_hash(hash.trim())
        {
            self.outcome.grabbed = Some(Grabbed::Magnet(magnet_link(hash.trim(), &title)));
            return Ok(State::Next(self.requests.len()));
        }
        match page {
            Some((i, resp)) => {
                self.dl.as_mut().expect("a download run").phase = Phase::File;
                self.grab_answer(i, resp)
            }
            None => {
                let req = self.link_request()?;
                Ok(self.download_send(req, Phase::File))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_uri_parts_as_dotnet_gives_them() {
        let u = DownloadUri::new("http://127.0.5.14:18100/site/dlbefore/details.php?id=1&hit=1");
        assert_eq!(u.part("AbsoluteUri"), "http://127.0.5.14:18100/site/dlbefore/details.php?id=1&hit=1");
        assert_eq!(u.part("AbsolutePath"), "/site/dlbefore/details.php");
        assert_eq!(u.part("PathAndQuery"), "/site/dlbefore/details.php?id=1&hit=1");
        assert_eq!((u.part("Scheme"), u.part("Host"), u.part("Port")), ("http", "127.0.5.14", "18100"));
        assert_eq!((u.query("id"), u.query("hit"), u.query("none")), (Some("1"), Some("1"), None));
        let u = DownloadUri::new("https://Site.example/a/info/7?x=a%20b+c&x=2#frag");
        assert_eq!((u.part("Host"), u.part("Port"), u.part("AbsolutePath")), ("site.example", "443", "/a/info/7"));
        assert_eq!(u.query("x"), Some("a b c,2"));
        assert_eq!(DownloadUri::new("http://h/").part("PathAndQuery"), "/");
    }

    #[test]
    fn magnet_as_the_download_block_answers_it() {
        // `dl-hash-chars`, as Prowlarr answered it (trackers cut).
        let m = magnet_link("abcdef0123456789abcdef0123456789abcdef01", "A+B (x) !*'~.-_ é日 #%25 ü,;=$@[]");
        assert!(m.starts_with("magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&dn=A%2bB%20(x)%20!*%27~.-_%20%C3%A9%E6%97%A5%20%23%2525%20%C3%BC%2c%3b%3d%24%40%5b%5d&tr=http%3a%2f%2ftracker.opentrackr.org%3a1337%2fannounce&tr="), "{m}");
    }

    #[test]
    fn before_parts_dredgr_does_not_run_fail_the_grab_unasked() {
        use crate::date::{Clock, Timestamp, UTC};
        use crate::login::Session;
        use crate::search::{CompiledDefinition, Config, Step};
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrdlbefore.yml"))
            .expect("probe");
        for (extra, what) in [
            ("    pathselector:\n      selector: a\n", "pathselector"),
            ("    queryseparator: \"&\"\n", "queryseparator"),
        ] {
            let def = text.replacen("  before:\n", &format!("  before:\n{extra}"), 1);
            let compiled = CompiledDefinition::compile(&def).expect("loads");
            let config = Config::new(&compiled.definition, "http://site.invalid/");
            let mut session = Session::new();
            let clock = Clock { now: Timestamp(1_800_000_000), zone: &UTC };
            let mut run = compiled.grab(&config, &mut session, "http://site.invalid/details.php?id=1", clock);
            match run.step() {
                Step::Done(Err(SearchError::Unsupported(w))) => assert!(w.contains(what), "{w}"),
                other => panic!("{what}: {other:?}"),
            }
        }
    }

    #[test]
    fn torrents_are_dictionaries_with_info() {
        for good in [
            &b"d4:infod6:lengthi1eee"[..],
            b"d8:announce3:url4:infod4:name1:aee",
            b"d4:infodee\n",
            b"d1:ai1e4:infod1:bi2eee",
        ] {
            assert!(is_torrent(good), "{}", String::from_utf8_lossy(good));
        }
        // The probe's three refused bodies; `info` not a dictionary, or only inside one; broken.
        for bad in [
            &b"hello"[..],
            b"",
            b"d3:fooi1ee",
            b"d4:infoi1ee",
            b"d1:ad4:infodeee",
            b"d4:infod",
            b"d4:info",
            b"l4:infodee",
            b"<html>",
            b"di1e4:infodee",
        ] {
            assert!(!is_torrent(bad), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn bencode_dictionaries_only() {
        for good in [&b"d3:fooi1ee"[..], b"de", b"d4:infod6:lengthi1eee", b"d1:ali-3e0:ee"] {
            assert!(is_bencode_dict(good), "{}", String::from_utf8_lossy(good));
        }
        for bad in [
            &b"hello"[..],
            b"",
            b"d",
            b"d3:fooi1e",
            b"d3:fooi1eex",
            b"li1ee",
            b"d3:fooiee",
            b"d9:fooe",
            b"<html>",
            b"di1ei2ee",
        ] {
            assert!(!is_bencode_dict(bad), "{}", String::from_utf8_lossy(bad));
        }
    }
}
