//! NZBIndex, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/NzbIndex.cs`
//! speaks (read as data, the custom-code rule); a public Usenet search engine, no login, an
//! optional API key; its releases are nzb files, written as Newznab's. Checked against Prowlarr
//! in the mock: goldens `native/nzbindex.json` and `nzbindex-clock.json` (`cargo xt compare
//! native nzbindex`), replayed by `compare_native::replay`.
//!
//! - Search: `GET <base>api/search?max=<limit>[&key=<key>][&q=<term>][&p=<page>]`, `Accept:
//!   application/json`; the term cleaned (a TV search's episode added), left out when blank;
//!   the app's limit as `max` (100 unset), its offset as the page `offset / limit` when past the
//!   first. A limit of 0 is asked as unset (Prowlarr divides by it and fails, EXPLAINED
//!   `nzbindex-limit-zero`). Redirects followed; any answer but 200, or one whose content type
//!   lacks `application/json`, fails.
//! - Answer: `{"error": .., "data": {"content": [..]}}` read as Newtonsoft's `JObject` reads it
//!   (comments, trailing commas, the last of a key twice); `error` true fails the search with
//!   its `errorMessage`. Each collection is a release in Other, in the site's order: its title
//!   the first quoted part of its `name` less a file extension (none: left out), `collection/<id>`
//!   its GUID and details, `api/download/<id>.nzb` its file, `posted` its date, `size`,
//!   `fileCount` its files. No caps categories: a search for any category asks nothing.
//! - Grab: the app is sent to the file's link (Prowlarr's 301, the site not asked; the server's,
//!   `api::grab`).

use std::time::Duration;

use dredgr_engine::categories::CategoryMap;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde_json::Value;

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "nzbindex",
    name: "NZBIndex",
    implementation: "NzbIndex",
    description: "A Usenet Indexer",
    language: "en-US",
    links: &["https://nzbindex.com/"],
    legacy: &[],
    privacy: Privacy::Public,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-5xx-asked-again",
        "native-add-empty",
        "rows-left-out",
        "nzbindex-limit-zero",
        "nzbindex-401-once",
        "nzbindex-negative-files",
        "nzbindex-combining-term",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

pub const API_KEY: &str = "apiKey";

const SETTINGS: &[Setting] = &[Setting {
    name: API_KEY,
    label: "API Key",
    kind: SettingKind::Password,
    help: "Site API Key (optional: searching works without one, but with a lower rate limit)",
    required: false,
    default: "",
}];

/// Least time between two requests: Prowlarr's default (NZBIndex sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer and what the API is asked for when the app names no limit.
const PAGE: u32 = 100;

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

/// The one category: Other.
const OTHER: u32 = 8000;

/// .NET's `DateTime` range in Unix seconds: 0001-01-01 to 9999-12-31 23:59:59.
const EARLIEST: i64 = -62_135_596_800;
const LATEST: i64 = 253_402_300_799;

#[derive(Debug)]
pub struct NzbIndex {
    pub(crate) base: String,
    /// The API key, trimmed; empty for none.
    key: String,
    pub(crate) caps: Caps,
}

impl NzbIndex {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> NzbIndex {
        let q = || Mode { params: vec!["q"] };
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: q(),
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: q(),
            music: q(),
            book: q(),
            map: CategoryMap { mappings: Vec::new() },
            ..Caps::default()
        };
        NzbIndex { base, key: get(API_KEY).trim().to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        if self.key.is_empty() { Vec::new() } else { vec![self.key.as_str()] }
    }

    /// The term the API is asked for: cleaned, a TV search's episode added, trimmed; none when
    /// blank.
    fn term(q: &Query) -> Option<String> {
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let t = match q.kind {
            SearchType::Tv => format!("{words} {}", crate::avistaz::episode_term(q, false)),
            _ => words,
        };
        let t = t.trim();
        (!t.is_empty()).then(|| t.to_string())
    }

    /// The search's address; none when the site is not asked (a mode, parameter or category the
    /// caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // A limit of 0 is no limit (EXPLAINED nzbindex-limit-zero).
        let limit = q.limit.filter(|&l| l > 0).unwrap_or(PAGE);
        let mut url = format!("{}/api/search?", self.base.trim_end_matches('/'));
        push_pair(&mut url, "max", &limit.to_string());
        if !self.key.is_empty() {
            push_pair(&mut url, "key", &self.key);
        }
        if let Some(term) = Self::term(q) {
            push_pair(&mut url, "q", &term);
        }
        let page = q.offset.unwrap_or(0) / limit;
        if page > 0 {
            push_pair(&mut url, "p", &page.to_string());
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = if url.is_some() { State::Ask } else { State::Done };
        SearchRun { t: self, url: url.unwrap_or_default(), hops: 0, state, result: None, clock }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// An NZBIndex search in progress.
pub struct SearchRun<'a> {
    t: &'a NzbIndex,
    url: String,
    hops: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Accept".into(), "application/json".into())],
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("NZBIndex: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "NZBIndex: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = dredgr_engine::release::resolve_url(&self.url, location);
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            // Prowlarr's check of the content type: `application/json` in it, as written
            // (observed `json-charset` read; `json-upper`, `json-problem`, `text-plain`,
            // `no-type` fail).
            200 if !resp.header("content-type").is_some_and(|t| t.contains("application/json")) => {
                Err(SearchError::Response(format!(
                    "NZBIndex answered {}, not JSON",
                    resp.header("content-type").unwrap_or("no content type")
                )))
            }
            200 => read(self.t, &resp.body, resp.header("content-type").unwrap_or(""), &self.clock),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's collections, in its order. A body after a byte order mark fails (observed
/// `bom` on Prowlarr 3.1, where the other trackers read with Newtonsoft skip it).
fn read(t: &NzbIndex, body: &[u8], content_type: &str, _clock: &Clock<'_>) -> Result<Outcome, SearchError> {
    if body.starts_with(b"\xEF\xBB\xBF") {
        return Err(SearchError::Response(
            "NZBIndex's answer is not JSON as expected: it starts with a byte order mark".into(),
        ));
    }
    let answer: Value = crate::strict::from_slice_newtonsoft(body, content_type)
        .map_err(|e| SearchError::Response(format!("NZBIndex's answer is not JSON as expected: {e}")))?;
    let Value::Object(answer) = answer else {
        return Err(SearchError::Response("NZBIndex's answer is not a JSON object".into()));
    };
    let error =
        boolean(answer.get("error")).map_err(|e| SearchError::Response(format!("NZBIndex's answer: error {e}")))?;
    if error {
        let message = text(answer.get("errorMessage")).ok().flatten().unwrap_or_default();
        return Err(SearchError::Response(format!("NZBIndex API error: {message}")));
    }
    // `data.content`; `data` null or not an object fails (Newtonsoft cannot index it), missing
    // or a `content` that is not a list is no collections (observed `data-null`, `data-array`;
    // `empty-object`, `content-null`, `content-object`).
    let content = match answer.get("data") {
        None => None,
        Some(Value::Object(data)) => data.get("content").and_then(Value::as_array),
        Some(_) => return Err(SearchError::Response("NZBIndex's answer: data is not an object".into())),
    };
    let mut tally = Rows::default();
    let mut releases = Releases::default();
    let Some(content) = content else { return tally.end(releases) };
    releases.reserve(content.len(), 160);
    for row in content {
        if let Some(Some(release)) = tally.count(release(t, row))? {
            releases.push(&release);
        }
    }
    // A GUID twice (one id): the first kept (observed `shapes`).
    releases.dedup_by_guid();
    tally.end(releases)
}

/// The title of a post's subject: its first quoted part that holds no `:` or `/`, less a file
/// extension (Prowlarr's `"(?<title>[^:\/]*?)(?:\.(rar|nfo|mkv|par2|001|nzb|url|zip|r[0-9]{2}))?"`).
fn title(name: &str) -> Option<String> {
    static TITLE: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let re = TITLE.get_or_init(|| {
        dredgr_engine::regex::Regex::new(r#""([^:/]*?)(?:\.(?:rar|nfo|mkv|par2|001|nzb|url|zip|r[0-9]{2}))?""#)
            .expect("the pattern compiles")
    });
    re.captures(name).ok().flatten().and_then(|c| c.get(1).map(str::to_string))
}

/// A collection as a release; none for one without an id or a title, an error for one Prowlarr
/// cannot read (it fails the search on it; dredgr leaves it out, EXPLAINED rows-left-out).
fn release(t: &NzbIndex, row: &Value) -> Result<Option<Release>, SearchError> {
    let Value::Object(row) = row else {
        return Err(SearchError::Row(format!("a collection that is not an object: {row}")));
    };
    let id = text(row.get("id")).map_err(|e| SearchError::Row(format!("id {e}")))?;
    let name = text(row.get("name"))
        .map_err(|e| SearchError::Row(format!("name {e}")))?
        .ok_or_else(|| SearchError::Row("a collection without a name".into()))?;
    let (Some(id), Some(title)) = (id.filter(|i| !i.trim().is_empty()), title(&name).filter(|t| !t.trim().is_empty()))
    else {
        return Ok(None);
    };
    let posted = whole(row.get("posted"), i64::MIN, i64::MAX).map_err(|e| SearchError::Row(format!("posted {e}")))?;
    if !(EARLIEST..=LATEST).contains(&posted) {
        return Err(SearchError::Row(format!("a posting time out of .NET's range: {posted}")));
    }
    let size = whole(row.get("size"), i64::MIN, i64::MAX).map_err(|e| SearchError::Row(format!("size {e}")))?;
    let files = whole(row.get("fileCount"), i64::from(i32::MIN), i64::from(i32::MAX))
        .map_err(|e| SearchError::Row(format!("fileCount {e}")))?;
    let base = t.base.trim_end_matches('/');
    let details = format!("{base}/collection/{id}");
    Ok(Some(Release {
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{base}/api/download/{id}.nzb")),
        categories: vec![OTHER],
        published: Timestamp(posted),
        size: Some(size),
        // A count below zero left out (Prowlarr writes it: EXPLAINED nzbindex-negative-files).
        files: u64::try_from(files).ok(),
        title,
        ..Release::default()
    }))
}

/// Whether a JSON number is beyond 64 bits signed: Newtonsoft reads it as a `BigInteger`, which
/// converts to nothing.
fn big(n: &serde_json::Number) -> bool {
    n.is_u64() && n.as_i64().is_none()
}

/// A value as Newtonsoft's `Value<string>` gives it: none when missing or null; a number or
/// `true`/`false` (`True`, `False`) as text; a list or object fails.
fn text(v: Option<&Value>) -> Result<Option<String>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Bool(b)) => Ok(Some(if *b { "True" } else { "False" }.into())),
        Some(Value::Number(n)) if big(n) => Err(format!("{n} is beyond 64 bits")),
        Some(Value::Number(n)) => {
            Ok(Some(n.as_i64().map_or_else(|| n.as_f64().unwrap_or(0.0).to_string(), |i| i.to_string())))
        }
        Some(other) => Err(format!("{other} is not a value")),
    }
}

/// A value as Newtonsoft's `Value<long>` or `Value<int>` gives it, within `min..=max`: 0 when
/// missing; a whole number; a fraction rounded half to even; a text as `long.Parse` reads it;
/// `true` 1, `false` 0. Null, a list, an object, anything out of range fails (observed
/// `posted-null`, `size-huge`, `files-big`, `posted-iso`; `posted-float`, `size-text`).
fn whole(v: Option<&Value>, min: i64, max: i64) -> Result<i64, String> {
    let n = match v {
        None => return Ok(0),
        Some(Value::Number(n)) if big(n) => return Err(format!("{n} is beyond 64 bits")),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => i,
            None => {
                let f = n.as_f64().unwrap_or(f64::NAN).round_ties_even();
                if !f.is_finite() || f < min as f64 || f > max as f64 {
                    return Err(format!("{n} is out of range"));
                }
                f as i64
            }
        },
        Some(Value::String(s)) => {
            crate::lenient::parse_int64(s).ok_or_else(|| format!("{s:?} is not a whole number"))?
        }
        Some(Value::Bool(b)) => i64::from(*b),
        Some(other) => return Err(format!("{other} is not a number")),
    };
    if (min..=max).contains(&n) { Ok(n) } else { Err(format!("{n} is out of range")) }
}

/// A value as Newtonsoft's `Value<bool>` gives it: false when missing; a number true unless 0;
/// a text as `bool.Parse` reads it. Null, a list, an object fail (observed `api-error-null`,
/// `api-error-number`, `api-error-text`).
fn boolean(v: Option<&Value>) -> Result<bool, String> {
    match v {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Number(n)) => Ok(n.as_f64().is_some_and(|f| f != 0.0)),
        Some(Value::String(s)) => match s.trim_matches(|c: char| c.is_whitespace() || c == '\0') {
            t if t.eq_ignore_ascii_case("true") => Ok(true),
            t if t.eq_ignore_ascii_case("false") => Ok(false),
            _ => Err(format!("{s:?} is not true or false")),
        },
        Some(other) => Err(format!("{other} is not true or false")),
    }
}
