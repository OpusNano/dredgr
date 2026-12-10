//! L2 of the corpus run (`cargo xtask corpus`): the requests each definition makes.
//!
//! Every definition in scope is asked a query matrix trimmed to its own modes and categories,
//! through Prowlarr's Torznab feed, while its mock site answers every request with one page of the
//! definition's own response kind that holds no rows. The mock's log shows what Prowlarr sent;
//! dredgr's engine is run on the same queries and fed the same page, and the two lists of requests
//! are compared (count, method, path and query, body, and every header the engine sets), as is
//! the outcome (no results on both sides, or a failure on both). Prowlarr's side is written to
//! `verify/golden/prowlarr-<v>/corpus/<id>/search.json`, which `cargo test` replays.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dredgr_engine::categories::{CategoryMap, parent};
use dredgr_engine::date::{Clock, Timestamp, Zone};
use dredgr_engine::definition::{Definition, ResponseKind};
use dredgr_engine::login::Session;
use dredgr_engine::search::{
    CompiledDefinition, Config, Method, Outcome, Request, Response, SearchError, run_blocking,
};
use serde_json::{Value, json};

use crate::compare::{feed_items, query_from};
use crate::http;
use crate::rig;

/// Prowlarr's own spacing of requests to one indexer is waited out here too, as `compare` does.
const SPACING: Duration = Duration::from_millis(2100);

/// The page every request of a definition is answered with.
#[derive(Clone, Debug)]
pub(crate) struct Page {
    pub content_type: String,
    /// The bytes as sent: in the definition's encoding.
    pub body: Vec<u8>,
}

impl Page {
    /// An HTML page of a definition: `text` written in its encoding (characters the encoding
    /// lacks as character references), its name in the charset as a site in it sends it.
    pub(crate) fn html(def: &Definition, text: &str) -> Page {
        let (charset, body) = in_encoding(&def.encoding, text);
        Page { content_type: format!("text/html; charset={charset}"), body }
    }

    /// As a golden document keeps it: `{"content_type": ..., "body": ...}`, the body a text or
    /// `{"latin1": ...}` (`compare::golden_body`).
    pub(crate) fn to_json(&self) -> Value {
        json!({"content_type": self.content_type, "body": crate::compare::golden_body(&self.body)})
    }

    /// The page of a golden document (`to_json`'s form).
    pub(crate) fn from_json(v: &Value) -> Page {
        Page {
            content_type: v["content_type"].as_str().expect("content type").into(),
            body: crate::compare::golden_body_bytes(&v["body"]),
        }
    }

    /// As the mock takes a route or fallback answer: a body that is not UTF-8 one character per
    /// byte, flagged `body_latin1`.
    pub(crate) fn to_mock(&self) -> Value {
        mock_route(&self.content_type, &self.body)
    }
}

/// A mock answer's `content_type`, `body` and `body_latin1` for a body of bytes.
pub(crate) fn mock_route(content_type: &str, body: &[u8]) -> Value {
    match std::str::from_utf8(body) {
        Ok(text) => json!({"content_type": content_type, "body": text}),
        Err(_) => {
            json!({"content_type": content_type, "body": body.iter().map(|&b| char::from(b)).collect::<String>(), "body_latin1": true})
        }
    }
}

/// `text` (a page) written in the encoding named `encoding`, and the charset to send it with:
/// UTF-8 as it is; a single-byte encoding byte by byte by the engine's decoding table inverted,
/// a character it lacks as a character reference (`&#1234;`), which the page then reads as that
/// character in text and attribute values, as a site in that encoding writes it. Corpus pages
/// hold no raw text elements where a reference would stay as written.
pub(crate) fn in_encoding(encoding: &str, text: &str) -> (String, Vec<u8>) {
    let e = dredgr_engine::encoding::lookup(encoding).unwrap_or_else(|| panic!("encoding {encoding} is not known"));
    if e.is_utf8() {
        return ("utf-8".into(), text.as_bytes().to_vec());
    }
    let high: Vec<(char, u8)> = (0x80..=0xFFu8).filter_map(|b| e.decode(&[b]).chars().next().map(|c| (c, b))).collect();
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c as u8);
        } else if let Some(&(_, b)) = high.iter().find(|(h, _)| *h == c) {
            out.push(b);
        } else {
            out.extend_from_slice(format!("&#{};", u32::from(c)).as_bytes());
        }
    }
    (encoding.trim().to_string(), out)
}

/// A page of the definition's response kind with no rows in it: for HTML a page with nothing on
/// it, for JSON the rows selector's path leading to an empty array (`data.items` gives
/// `{"data":{"items":[]}}`). Templates and pseudo-classes in the selector are left out of the
/// path; whether the page really has no rows is checked by both systems answering it.
pub(crate) fn empty_page(def: &Definition) -> Page {
    let json = !def.search.paths.is_empty() && def.search.paths.iter().all(|p| p.response == ResponseKind::Json);
    if !json {
        return Page::html(
            def,
            "<!DOCTYPE html>\n<html><head><title>Search</title></head><body><p>Nothing found.</p></body></html>\n",
        );
    }
    let selector = def.search.rows.selector.as_deref().unwrap_or("");
    Page { content_type: "application/json; charset=utf-8".into(), body: empty_json(selector).into_bytes() }
}

fn empty_json(selector: &str) -> String {
    let mut plain = String::new();
    let mut rest = selector;
    while let Some(i) = rest.find("{{") {
        plain.push_str(&rest[..i]);
        rest = rest[i..].find("}}").map_or("", |j| &rest[i + j + 2..]);
    }
    plain.push_str(rest);
    let path = plain.split(':').next().unwrap_or("").trim();
    let path = path.strip_prefix('$').unwrap_or(path).trim_start_matches('.');
    let mut value = json!([]);
    for name in path.split('.').filter(|n| !n.is_empty()).rev() {
        let mut object = serde_json::Map::new();
        object.insert(name.to_string(), value);
        value = Value::Object(object);
    }
    value.to_string()
}

/// The query matrix of one definition: `compare`'s cases for the modes it declares, and category
/// cases built from its own mappings.
pub(crate) fn cases(def: &Definition, cats: &CategoryMap) -> Vec<(String, Vec<(String, String)>)> {
    let s = |v: &[(&str, &str)]| v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut add = |name: &str, params: Vec<(String, String)>| out.push((name.to_string(), params));
    add("rss", s(&[("t", "search")]));
    add("keyword", s(&[("t", "search"), ("q", "hello world")]));
    add("punctuation", s(&[("t", "search"), ("q", "Hello, World! (2024) - Ünïcode & more's")]));
    add("limit", s(&[("t", "search"), ("q", "x"), ("limit", "50"), ("offset", "0")]));

    let cat = |name: &str, ids: String| (name.to_string(), s(&[("t", "search"), ("q", "x"), ("cat", &ids)]));
    let m = &cats.mappings;
    let mut cat_cases = Vec::new();
    if let Some(child) = m.iter().find(|m| m.standard % 1000 != 0) {
        cat_cases.push(cat("cat-child", child.standard.to_string()));
        cat_cases.push(cat("cat-parent", parent(child.standard).to_string()));
    }
    if let Some(top) = m.iter().find(|m| m.standard % 1000 == 0) {
        cat_cases.push(cat("cat-child-of-mapped-parent", (top.standard + 40).to_string()));
    }
    if let Some(custom) = m.iter().find_map(|m| m.custom) {
        cat_cases.push(cat("cat-custom", custom.to_string()));
    }
    let mut distinct: Vec<u32> = Vec::new();
    for x in m {
        if !distinct.contains(&x.standard) {
            distinct.push(x.standard);
        }
    }
    if distinct.len() >= 2 {
        let (a, b) = (distinct[0], distinct[distinct.len() - 1]);
        cat_cases.push(cat("cat-two-reversed", format!("{b},{a}")));
    }
    if let Some(un) = [7000u32, 3000, 8000, 6000, 1000, 4000, 5000, 2000]
        .into_iter()
        .find(|p| m.iter().all(|x| parent(x.standard) != *p))
    {
        cat_cases.push(cat("cat-unmapped", un.to_string()));
    }
    out.extend(cat_cases);

    let modes = &def.caps.modes;
    if modes.tv_search.is_some() {
        out.push((
            "tv-episode".into(),
            s(&[
                ("t", "tvsearch"),
                ("q", "The Show"),
                ("season", "1"),
                ("ep", "2"),
                ("imdbid", "tt0944947"),
                ("tvdbid", "121361"),
            ]),
        ));
        out.push(("tv-episode-q".into(), s(&[("t", "tvsearch"), ("q", "The Show"), ("season", "1"), ("ep", "2")])));
        out.push(("tv-season".into(), s(&[("t", "tvsearch"), ("q", "The Show"), ("season", "3")])));
        out.push((
            "tv-daily".into(),
            s(&[("t", "tvsearch"), ("q", "Daily Show"), ("season", "2024"), ("ep", "01/15")]),
        ));
        out.push(("tv-ids-only".into(), s(&[("t", "tvsearch"), ("tvdbid", "121361"), ("season", "1"), ("ep", "2")])));
        out.push(("tv-rss".into(), s(&[("t", "tvsearch")])));
        out.push((
            "tv-partial-ids".into(),
            s(&[("t", "tvsearch"), ("q", "x"), ("imdbid", "tt0944947"), ("tvmazeid", "82")]),
        ));
    }
    if modes.movie_search.is_some() {
        out.push((
            "movie-ids".into(),
            s(&[("t", "movie"), ("imdbid", "0133093"), ("tmdbid", "603"), ("year", "1999")]),
        ));
        out.push(("movie-keyword".into(), s(&[("t", "movie"), ("q", "The Matrix")])));
        out.push(("movie-year".into(), s(&[("t", "movie"), ("q", "x"), ("year", "1999")])));
        out.push(("movie-genre".into(), s(&[("t", "movie"), ("q", "x"), ("genre", "Action")])));
    }
    if modes.music_search.is_some() {
        out.push((
            "music-keyword".into(),
            s(&[("t", "music"), ("q", "x"), ("artist", "An Artist"), ("album", "An Album")]),
        ));
        out.push(("music-q".into(), s(&[("t", "music"), ("q", "x")])));
    }
    if modes.book_search.is_some() {
        out.push((
            "book-keyword".into(),
            s(&[("t", "book"), ("q", "x"), ("author", "An Author"), ("title", "A Title")]),
        ));
        out.push(("book-q".into(), s(&[("t", "book"), ("q", "x")])));
    }
    out
}

/// dredgr's engine on one case: the requests it sends and how the search ends. Each request is
/// given the answer the site gave Prowlarr's request at the same place (`upstream`), the page
/// where the record holds no other answer, and the page with status 200 past its end. The
/// session is the indexer's, kept from case to case as Prowlarr keeps it.
#[allow(clippy::too_many_arguments, reason = "the case, its site and the session it carries are separate inputs")]
pub(crate) fn dredgr_case(
    compiled: &CompiledDefinition,
    url: &str,
    settings: &[(String, String)],
    params: &[(String, String)],
    page: &Page,
    now: i64,
    zone: &dyn Zone,
    session: &mut Session,
    upstream: &[Value],
) -> (Vec<Request>, Result<Outcome, SearchError>) {
    let mut config = Config::new(&compiled.definition, url);
    for (k, v) in settings {
        config.set(k, v);
    }
    let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let query = query_from(&params);
    let clock = Clock { now: Timestamp(now), zone };
    let mut sent = Vec::new();
    let outcome = run_blocking(compiled.search(&config, session, &query, clock), |req| {
        sent.push(req.clone());
        answer_of(upstream.get(sent.len() - 1), page)
    });
    (sent, outcome)
}

/// The site's answer to a recorded request: its status, and its headers and body when the record
/// holds them (anything but the page), otherwise the page's.
fn answer_of(recorded: Option<&Value>, page: &Page) -> Response {
    let status = recorded.and_then(|r| r["status"].as_u64()).unwrap_or(200) as u16;
    match recorded.filter(|r| r.get("resp_body").is_some()) {
        Some(r) => Response {
            status,
            headers: r["resp_headers"]
                .as_array()
                .map(|h| {
                    h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect()
                })
                .unwrap_or_default(),
            body: crate::compare::golden_body_bytes(&r["resp_body"]),
        },
        None => Response {
            status,
            headers: vec![("Content-Type".into(), page.content_type.clone())],
            body: page.body.clone(),
        },
    }
}

/// Headers the session and the login put on requests: compared both ways, so one Prowlarr sends
/// and dredgr does not is a difference too (other headers of Prowlarr's own are not compared).
const BOTH_WAYS: &[&str] = &["cookie", "referer"];

/// The differences between the requests Prowlarr sent (as the mock logged them) and dredgr's.
pub(crate) fn diff_requests(prowlarr: &[Value], dredgr: &[Request]) -> Vec<String> {
    let mut out = Vec::new();
    if prowlarr.len() != dredgr.len() {
        let uris = |v: Vec<String>| v.join(" ; ");
        out.push(format!(
            "Prowlarr sent {} request(s), dredgr {}: prowlarr [{}] dredgr [{}]",
            prowlarr.len(),
            dredgr.len(),
            uris(prowlarr.iter().map(|p| p["uri"].as_str().unwrap_or("").to_string()).collect()),
            uris(dredgr.iter().map(uri_of).collect())
        ));
    }
    for (n, (p, d)) in prowlarr.iter().zip(dredgr).enumerate() {
        let d_uri = uri_of(d);
        if p["uri"].as_str() != Some(d_uri.as_str()) {
            out.push(format!("request {n}: uri prowlarr {} | dredgr {d_uri}", p["uri"]));
        }
        let d_method = if d.method == Method::Post { "POST" } else { "GET" };
        if p["method"].as_str() != Some(d_method) {
            out.push(format!("request {n}: method prowlarr {} | dredgr {d_method}", p["method"]));
        }
        if p["body"].as_str().unwrap_or("") != d.body.as_deref().unwrap_or("") {
            out.push(format!("request {n}: body prowlarr {} | dredgr {:?}", p["body"], d.body));
        }
        let p_headers: Vec<(String, &str)> = p["headers"]
            .as_array()
            .map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?))).collect())
            .unwrap_or_default();
        for (name, value) in &d.headers {
            let found: Vec<&str> =
                p_headers.iter().filter(|(n, _)| *n == name.to_ascii_lowercase()).map(|(_, v)| *v).collect();
            if !found.contains(&value.as_str()) {
                out.push(format!("request {n}: header {name}: prowlarr {found:?} | dredgr {value:?}"));
            }
        }
        for name in BOTH_WAYS {
            if let Some((_, v)) = p_headers.iter().find(|(k, _)| k == name)
                && !d.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
            {
                out.push(format!("request {n}: header {name}: prowlarr {v:?} | dredgr none"));
            }
        }
    }
    out
}

fn uri_of(r: &Request) -> String {
    r.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default()
}

/// Prowlarr's answer against dredgr's outcome: both found nothing, or both failed.
pub(crate) fn diff_outcome(
    status: u64,
    items: Option<usize>,
    error: &str,
    d: &Result<Outcome, SearchError>,
) -> Option<String> {
    match (status, d) {
        (200, Ok(o)) if items == Some(o.releases.len()) => None,
        (200, Ok(o)) => Some(format!("Prowlarr {items:?} items, dredgr {}", o.releases.len())),
        (200, Err(e)) => Some(format!("Prowlarr succeeded with {items:?} items, dredgr failed: {e}")),
        (_, Ok(o)) => Some(format!(
            "Prowlarr failed ({status} {error:.200}), dredgr succeeded with {} releases",
            o.releases.len()
        )),
        (_, Err(_)) => None,
    }
}

/// Prowlarr's feed items against the ones dredgr's feed writer makes of the same releases, in
/// order (`compare`'s item diff: every element and attribute but the download links).
fn diff_feed(
    feed: &str,
    o: &Outcome,
    g: &Value,
    compiled: &CompiledDefinition,
    clock: &Clock<'_>,
    slack: i64,
) -> Vec<String> {
    let theirs = feed_items(feed);
    let name = g["indexer"]["name"].as_str().expect("indexer name");
    let id = g["indexer"]["id"].as_u64().expect("indexer id");
    let ours = crate::compare::dredgr_items(&o.releases, name, id, compiled.definition.privacy, clock.zone);
    let mut out = Vec::new();
    if theirs.len() != ours.len() {
        out.push(format!("Prowlarr {} items, dredgr {}", theirs.len(), ours.len()));
    }
    for (i, (p, d)) in theirs.iter().zip(&ours).enumerate() {
        for (k, what) in crate::compare::diff_items(p, d, clock, slack) {
            out.push(format!("item {i}: {k}: {what}"));
        }
    }
    out
}

/// One definition in L2.
pub(crate) struct Job<'a> {
    pub site: String,
    pub prowlarr_id: u64,
    pub definition: &'a Definition,
    pub categories: &'a CategoryMap,
    /// The page the site answers searches with; answers other than it are recorded.
    pub page: &'a Page,
}

/// Prowlarr's side of one case.
pub(crate) struct Answer {
    pub case: String,
    pub params: Vec<(String, String)>,
    pub status: u16,
    pub body: String,
    pub upstream: Vec<Value>,
    /// The digest of each of `upstream`'s answers in full (`answer_digest`).
    pub answers: Vec<String>,
}

/// Runs every job's cases through Prowlarr, `threads` definitions at a time, each definition's
/// cases one after the other. A definition stops at its first failed search: Prowlarr disables an
/// indexer after a failure and answers from back-off without asking the site.
pub(crate) fn run_prowlarr(jobs: &[Job<'_>], key: &str, threads: usize) -> Vec<Vec<Answer>> {
    let next = Mutex::new(0usize);
    let results: Mutex<HashMap<usize, (Vec<Answer>, f64)>> = Mutex::new(HashMap::new());
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        let i = *n;
                        *n += 1;
                        i
                    };
                    let Some(job) = jobs.get(i) else { break };
                    let t = Instant::now();
                    let answers = run_job(job, key);
                    let took = t.elapsed().as_secs_f64();
                    let done = {
                        let mut r = results.lock().unwrap();
                        r.insert(i, (answers, took));
                        r.len()
                    };
                    if done % 20 == 0 {
                        eprintln!(
                            "corpus L2: {done} of {} definitions through Prowlarr ({:.0} s)",
                            jobs.len(),
                            started.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    let mut slowest: Vec<(f64, usize, &str)> =
        results.iter().map(|(&i, (a, took))| (*took, a.len(), jobs[i].site.as_str())).collect();
    slowest.sort_by(|a, b| b.0.total_cmp(&a.0));
    let shown: Vec<String> =
        slowest.iter().take(3).map(|(took, n, site)| format!("{site} {took:.0} s for {n} cases")).collect();
    eprintln!("corpus L2: slowest {}", shown.join(", "));
    (0..jobs.len()).map(|i| results.remove(&i).map(|(a, _)| a).unwrap_or_default()).collect()
}

fn run_job(job: &Job<'_>, key: &str) -> Vec<Answer> {
    let mut answers = Vec::new();
    let mut seen = site_log(&job.site).len();
    let mut last: Option<Instant> = None;
    for (case, params) in cases(job.definition, job.categories) {
        if let Some(t) = last
            && t.elapsed() < SPACING
        {
            std::thread::sleep(SPACING - t.elapsed());
        }
        let answer = ask(&job.site, job.prowlarr_id, key, case, params, &job.page.body, &mut seen);
        last = Some(Instant::now());
        let failed = answer.status != 200;
        answers.push(answer);
        if failed {
            break;
        }
    }
    answers
}

/// One case through Prowlarr's feed, with the requests its site logged meanwhile (`seen`: the
/// log entries already taken). Answers other than `page` are kept with the headers a client acts
/// on.
pub(crate) fn ask(
    site: &str,
    prowlarr_id: u64,
    key: &str,
    case: String,
    params: Vec<(String, String)>,
    page: &[u8],
    seen: &mut usize,
) -> Answer {
    ask_at(&rig::prowlarr_url(""), site, prowlarr_id, key, case, params, page, seen)
}

/// [`ask`] through the feed at `base` (`http://host:port` and the URL base): Prowlarr's or
/// dredgr's.
#[allow(clippy::too_many_arguments, reason = "the case and where it is asked are separate inputs")]
pub(crate) fn ask_at(
    base: &str,
    site: &str,
    prowlarr_id: u64,
    key: &str,
    case: String,
    params: Vec<(String, String)>,
    page: &[u8],
    seen: &mut usize,
) -> Answer {
    let page = crate::compare::golden_body(page);
    let p: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let url = format!("{base}/{prowlarr_id}/api?{}&extended=1&apikey={key}", crate::compare::encode(&p));
    let mut reply = http::get(&url, 180).unwrap_or_else(|e| panic!("{site} {case}: feed at {base}: {e}"));
    // Prowlarr's own database races when several searches first write a config key at once
    // (seen once: HTTP 500 "UNIQUE constraint failed: Config.Key"); that search is
    // asked again, and only the second one's requests are kept.
    if reply.status == 500 && reply.body.contains("UNIQUE constraint failed: Config.Key") {
        eprintln!("{site} {case}: Prowlarr's config table raced (HTTP 500); asking again");
        std::thread::sleep(SPACING);
        *seen = site_log(site).len();
        reply = http::get(&url, 180).unwrap_or_else(|e| panic!("{site} {case}: feed at {base}: {e}"));
    }
    let (upstream, answers) = upstream_since(site, seen, Some(&page));
    Answer { case, params, status: reply.status, body: reply.body.replace(key, "{APIKEY}"), upstream, answers }
}

/// The requests a site logged since `seen` (the log entries already taken, moved on), as a
/// golden keeps them: answers other than `page` (every answer, without one) with their body and
/// the headers a client acts on; and the digest of each of those answers in full
/// (`answer_digest`).
pub(crate) fn upstream_since(site: &str, seen: &mut usize, page: Option<&Value>) -> (Vec<Value>, Vec<String>) {
    let log = site_log(site);
    let new = &log[(*seen).min(log.len())..];
    let upstream: Vec<Value> = new
        .iter()
        .map(|e| {
            let mut entry = request_of(e);
            entry["status"] = e["status"].clone();
            if e["status"] != 200 || page.is_none_or(|p| crate::compare::logged_body(e, "resp_body") != *p) {
                let kept: Vec<Value> = e["resp_headers"]
                    .as_array()
                    .map(|h| {
                        h.iter()
                            .filter(|kv| {
                                kv[0].as_str().is_some_and(|k| {
                                    matches!(
                                        k.to_ascii_lowercase().as_str(),
                                        "content-type" | "location" | "set-cookie"
                                    )
                                })
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                entry["resp_headers"] = json!(kept);
                entry["resp_body"] = crate::compare::logged_body(e, "resp_body");
            }
            entry
        })
        .collect();
    let answers = new.iter().map(answer_digest).collect();
    *seen = log.len();
    (upstream, answers)
}

/// A logged request as a golden keeps it: method, URI, body and headers, without the two that
/// change on every run of the same request (`host` follows the site, `traceparent` is random).
pub(crate) fn request_of(e: &Value) -> Value {
    let headers: Vec<Value> = e["headers"]
        .as_array()
        .map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "host"))).cloned().collect())
        .unwrap_or_default();
    json!({"method": e["method"], "uri": e["uri"], "body": crate::compare::logged_body(e, "body"), "headers": headers})
}

/// The digest of a logged answer in full, as a recording site logs it: status, every header
/// (the mock's sequence number aside, added after logging) and the body.
pub(crate) fn answer_digest(e: &Value) -> String {
    let answer = json!([e["status"], e["resp_headers"], e["resp_body"], e["resp_body_latin1"]]);
    crate::corpus::hex(&dredgr_engine::sha1::sha1(answer.to_string().as_bytes()))
}

pub(crate) fn site_log(site: &str) -> Vec<Value> {
    crate::compare::mock("GET", &format!("/__mock/log?site={site}"), None)
        .json()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// A setting or parameter list as a golden document writes it (`[["k", "v"], ...]`).
pub(crate) fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .expect("pairs")
        .iter()
        .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
        .collect()
}

/// One case of a golden document.
pub(crate) fn case_json(a: &Answer) -> Value {
    json!({
        "case": a.case,
        "params": a.params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "status": a.status,
        "items": (a.status == 200).then(|| feed_items(&a.body).len()),
        "error": if a.status == 200 { Value::Null } else { json!(a.body) },
        "upstream": a.upstream,
    })
}

/// The golden document of one definition's L2 run, without `cases_planned` (the caller's).
pub(crate) fn golden(
    version: &str,
    src: &crate::corpus::Source,
    url: &str,
    settings: &[(String, String)],
    page: &Page,
    now: i64,
    answers: &[Answer],
) -> Value {
    json!({
        "prowlarr": version,
        "definition": src.id,
        "file": src.file,
        "sha1": src.sha1,
        "url": url,
        "settings": settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "page": page.to_json(),
        "now": now,
        "zone": "the rig's local zone, Central European time",
        "cases": answers.iter().map(case_json).collect::<Vec<_>>(),
    })
}

/// dredgr's engine on a golden document's first case (`rss`, which logs in where the definition
/// does) with `page` answering every request the record holds no other answer for: how the
/// generated pages of L3 are checked before Prowlarr sees them.
pub(crate) fn first_case_on(
    g: &Value,
    compiled: &CompiledDefinition,
    page: &Page,
    zone: &dyn Zone,
) -> Result<Outcome, SearchError> {
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .expect("pairs")
            .iter()
            .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
            .collect()
    };
    let first = &g["cases"][0];
    let upstream = first["upstream"].as_array().expect("upstream");
    let now = g["now"].as_i64().expect("now");
    let outcome = dredgr_case(
        compiled,
        g["url"].as_str().expect("url"),
        &pairs(&g["settings"]),
        &pairs(&first["params"]),
        page,
        now,
        zone,
        &mut Session::new(),
        upstream,
    )
    .1;
    // A row dredgr leaves out fails the whole search in Prowlarr: a generated page
    // must have none, so the generator moves on from it as from a failed search.
    match outcome {
        Ok(o) if o.unread.is_some() => Err(SearchError::Row(o.unread.map(|u| u.first).unwrap_or_default())),
        other => other,
    }
}

/// dredgr's engine through a golden document's cases in order, one session (as `replay` keeps
/// it), then the first case's parameters on `page` (an L3 page): the session it leaves and how
/// that search ends. How a grab on the L3 page starts (`corpus_grab::plan`).
pub(crate) fn l3_search(
    g: &Value,
    compiled: &CompiledDefinition,
    page: &Page,
    now: i64,
    zone: &dyn Zone,
) -> (Session, Result<Outcome, SearchError>) {
    let url = g["url"].as_str().expect("url");
    let settings = pairs(&g["settings"]);
    let empty = Page::from_json(&g["page"]);
    let mut session = Session::new();
    for c in g["cases"].as_array().expect("cases") {
        let case_now = c["now"].as_i64().unwrap_or_else(|| g["now"].as_i64().expect("now"));
        let case_page = c.get("page").map(Page::from_json);
        let _ = dredgr_case(
            compiled,
            url,
            &settings,
            &pairs(&c["params"]),
            case_page.as_ref().unwrap_or(&empty),
            case_now,
            zone,
            &mut session,
            c["upstream"].as_array().expect("upstream"),
        );
    }
    let outcome =
        dredgr_case(compiled, url, &settings, &pairs(&g["cases"][0]["params"]), page, now, zone, &mut session, &[]).1;
    (session, outcome)
}

/// The indexer's settings as a golden document records them.
pub(crate) fn config_of(g: &Value, compiled: &CompiledDefinition) -> Config {
    let mut config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
    for kv in g["settings"].as_array().expect("settings") {
        config.set(kv[0].as_str().expect("name"), kv[1].as_str().expect("value"));
    }
    config
}

/// Runs `f` on every item, `threads` at a time; the results in the items' order.
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = Mutex::new(0usize);
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        *n += 1;
                        *n - 1
                    };
                    let Some(item) = items.get(i) else { break };
                    let r = f(item);
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    results.into_inner().unwrap().into_iter().map(|r| r.expect("every item ran")).collect()
}

/// Definitions Prowlarr cannot search at all: its template code throws before any request
/// (`verify/EXPLAINED.toml`). Their record must show exactly that (no request, every
/// case failed), and they stay at L1; dredgr's rendering is pinned by its own tests.
const PROWLARR_CANNOT_SEARCH: &[&str] = &[];

/// Replays a golden document against dredgr's engine; the differences, as `case: what` lines.
/// `Ok` holds whether every planned case ran (none were cut short by a failure in Prowlarr).
pub(crate) fn replay(g: &Value, compiled: &CompiledDefinition, zone: &dyn Zone) -> Result<bool, Vec<String>> {
    replay_seen(g, compiled, zone, &mut |_, _| {})
}

/// [`replay`], showing `seen` each search case's name and dredgr's outcome, in order.
pub(crate) fn replay_seen(
    g: &Value,
    compiled: &CompiledDefinition,
    zone: &dyn Zone,
    seen: &mut dyn FnMut(&str, &Result<Outcome, SearchError>),
) -> Result<bool, Vec<String>> {
    if PROWLARR_CANNOT_SEARCH.contains(&g["definition"].as_str().unwrap_or("")) {
        let cases = g["cases"].as_array().expect("cases");
        let as_declared = !cases.is_empty()
            && cases
                .iter()
                .all(|c| c["upstream"].as_array().is_some_and(Vec::is_empty) && c["status"].as_u64() != Some(200));
        return if as_declared {
            Ok(false)
        } else {
            Err(vec!["declared as one Prowlarr cannot search, but Prowlarr searched it: take it out of PROWLARR_CANNOT_SEARCH".into()])
        };
    }
    let url = g["url"].as_str().expect("url");
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .expect("pairs")
            .iter()
            .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
            .collect()
    };
    let settings = pairs(&g["settings"]);
    let page = Page::from_json(&g["page"]);
    let now = g["now"].as_i64().expect("now");
    let mut failures = Vec::new();
    let cases = g["cases"].as_array().expect("cases");
    let mut session = Session::new();
    let mut last_search: Option<Outcome> = None;
    for c in cases {
        let case = c["case"].as_str().expect("case");
        let upstream = c["upstream"].as_array().expect("upstream");
        if case == "grab" {
            let item = c["item"].as_u64().expect("item") as usize;
            let link =
                last_search.as_ref().and_then(|o| o.releases.get(item)).and_then(|r| r.download()).map(str::to_string);
            let clock = Clock { now: Timestamp(c["now"].as_i64().unwrap_or(now)), zone };
            crate::login::replay_grab(
                "grab",
                compiled,
                &config_of(g, compiled),
                clock,
                &mut session,
                link.as_deref(),
                upstream,
                &c["answer"],
                &mut failures,
            );
            continue;
        }
        let case_page = c.get("page").map(Page::from_json);
        let case_now = c["now"].as_i64().unwrap_or(now);
        let (sent, outcome) = dredgr_case(
            compiled,
            url,
            &settings,
            &pairs(&c["params"]),
            case_page.as_ref().unwrap_or(&page),
            case_now,
            zone,
            &mut session,
            upstream,
        );
        seen(case, &outcome);
        last_search = outcome.as_ref().ok().cloned();
        for d in diff_requests(upstream, &sent) {
            failures.push(format!("{case}: {d}"));
        }
        let items = c["items"].as_u64().map(|n| n as usize);
        if let Some(d) =
            diff_outcome(c["status"].as_u64().unwrap_or(0), items, c["error"].as_str().unwrap_or(""), &outcome)
        {
            failures.push(format!("{case}: {d}"));
        }
        if let (Some(feed), Ok(o)) = (c["feed"].as_str(), &outcome) {
            let clock = Clock { now: Timestamp(case_now), zone };
            // Prowlarr read `now` some time between asking and answering (an ask can wait out
            // its spacing, or a loaded machine), dredgr at the answer.
            let slack = 5 + c["asked"].as_i64().map_or(0, |asked| (case_now - asked).max(0));
            for d in diff_feed(feed, o, g, compiled, &clock, slack) {
                failures.push(format!("{case}: {d}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(cases.len() == g["cases_planned"].as_u64().unwrap_or(0) as usize)
    } else {
        Err(failures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_json_follows_the_rows_path() {
        assert_eq!(empty_json("data"), r#"{"data":[]}"#);
        assert_eq!(empty_json("$"), "[]");
        assert_eq!(empty_json("response.results"), r#"{"response":{"results":[]}}"#);
        assert_eq!(
            empty_json("data.data{{ if .Config.freeleech }}:not(a.b:contains(1)){{ else }}{{ end }}"),
            r#"{"data":{"data":[]}}"#
        );
        assert_eq!(
            empty_json("${{ if .Config.uploader }}:has(username:contains({{ .Config.uploader }})){{ else }}{{ end }}"),
            "[]"
        );
    }
}
