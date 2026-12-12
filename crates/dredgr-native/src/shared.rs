use std::borrow::Cow;

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::search::{Response, SearchError};

use crate::newton::Newton;
use crate::term;
use serde_json::Value;

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
pub(crate) fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// An address as Prowlarr's client asks it: the slashes that start its path as one (observed
/// `rows`: the link `<base>/dl/5101` asked as `/dl/5101`).
pub(crate) fn request_url(url: &str) -> String {
    let Some(at) = url.find("://").map(|i| i + 3) else { return url.to_string() };
    let Some(path) = url[at..].find('/').map(|i| at + i) else { return url.to_string() };
    let rest = url[path..].trim_start_matches('/');
    format!("{}/{rest}", &url[..path])
}

pub(crate) fn accept() -> (String, String) {
    ("Accept".to_string(), "text/html".to_string())
}

pub(crate) fn form() -> (String, String) {
    ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())
}

/// `text` escaped as .NET's `Uri.EscapeDataString` does (RFC 3986: all but the unreserved
/// characters, UTF-8 bytes in upper-case hex), appended to `out`.
pub(crate) fn escape_data(text: &str, out: &mut String) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
}

/// A page's text: ISO-8859-1, every byte its character (Prowlarr's encoding for the site, the
/// header's charset ignored).
pub(crate) fn decode(body: &[u8]) -> Cow<'_, str> {
    if body.is_ascii() {
        return String::from_utf8_lossy(body);
    }
    Cow::Owned(body.iter().map(|&b| char::from(b)).collect())
}

/// Whether an answer is a web page rather than a file.
pub(crate) fn is_page(resp: &Response) -> bool {
    resp.header("content-type").is_some_and(|c| c.to_ascii_lowercase().contains("text/html"))
        || resp.body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}

pub(crate) fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn has(body: &[u8], needle: &[u8]) -> bool {
    body.windows(needle.len()).any(|w| w == needle)
}

/// The redirect's target, resolved against `from`.
pub(crate) fn location(from: &str, resp: &Response) -> Option<String> {
    resp.header("location")
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| dredgr_engine::release::resolve_url(from, l))
}

pub(crate) fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Whether a link is absolute as .NET's `Uri` takes one: a scheme first (`link-relative`
/// fails the torrent; Prowlarr: the search).
pub(crate) fn is_absolute(link: &str) -> bool {
    let Some((scheme, _)) = link.split_once(':') else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A count as Prowlarr's `CoerceInt` reads it.
pub(crate) fn count(text: &str) -> Result<u64, SearchError> {
    dredgr_engine::release::parse_count(text).map_err(|e| SearchError::Row(e.to_string()))
}

/// The value of `name` in a link's query.
pub(crate) fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// `Time` as Prowlarr reads it into a `DateTime`: a date and time read as UTC (a date alone at
/// midnight, a fraction dropped), one naming its zone in it (observed `time-*`); null or
/// missing is none (shown as of the search). A number, or a text that is no date, fails.
pub(crate) fn utc_time(time: &Newton) -> Result<Option<Timestamp>, String> {
    match time {
        Newton::Null => Ok(None),
        Newton::Text(text) => term::date(text, &Clock { now: Timestamp(0), zone: &UTC })
            .map(Some)
            .ok_or_else(|| format!("a torrent's time {text:?} is not a date")),
        other => Err(format!("a torrent's time {} is not a date", other.shown())),
    }
}

/// A search's redirect as Prowlarr names it.
pub(crate) fn refused(url: &str, resp: &Response) -> SearchError {
    match resp.header("location").map(str::trim).filter(|l| !l.is_empty()) {
        Some(location) => SearchError::Response(format!(
            "Redirected to {} from indexer request",
            dredgr_engine::release::resolve_url(url, location)
        )),
        None => SearchError::Status(resp.status),
    }
}

/// A count as Prowlarr's `CoerceInt` reads it.
pub(crate) fn count_trimmed(text: &str) -> Result<u64, SearchError> {
    dredgr_engine::release::parse_count(net_trim(text)).map_err(|e| SearchError::Row(e.to_string()))
}

/// A count as Prowlarr's `CoerceInt` reads it.
pub(crate) fn count_with(text: &str, what: &str) -> Result<i64, SearchError> {
    dredgr_engine::release::parse_count(text)
        .map(|n| n as i64)
        .map_err(|e| SearchError::Row(format!("{what} {text:?}: {e}")))
}

/// Whether `url` is on the site at `base` (its cookies go there only).
pub(crate) fn on_site(base: &str, url: &str) -> bool {
    let origin = |u: &str| {
        u.split_once("://").map(|(s, rest)| {
            (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
        })
    };
    origin(url).is_some_and(|o| Some(o) == origin(base))
}

/// A redirect's target, or the status when it names none; none when the answer is no redirect.
pub(crate) fn redirect_target(from: &str, resp: &Response) -> Option<Result<String, SearchError>> {
    if !(300..=399).contains(&resp.status) {
        return None;
    }
    Some(
        resp.header("location")
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| dredgr_engine::release::resolve_url(from, l))
            .ok_or(SearchError::Status(resp.status)),
    )
}
