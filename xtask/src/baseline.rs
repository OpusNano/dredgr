//! `cargo xtask baseline`: measure the pinned Prowlarr against the mock and append the results to
//! the benchmark log. `cargo xtask bench`: the same scenarios against dredgr (or Prowlarr again).
//! `cargo xtask ab <A> <B>`: the same scenarios against two dredgr builds at once, alternating
//! between them sample by sample and burst by burst, so both meet the same machine load.
//!
//! Row ids are those of `docs/TARGETS.md`, a letter for the area (A startup, B local overhead,
//! C upstream economy, D fan-out and isolation, F repeat requests, G resources, X observed
//! failure signals) and a number.
//!
//! Every scenario takes the systems under test as a slice: one for `bench` and `baseline`, two
//! for `ab`. A second build has its own mock sites (named with a suffix, serving the first
//! build's pages byte for byte), its own port and its own files, so its requests, faults and log
//! entries never mix with the first's.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::http::{self, Reply};
use crate::rig::{self, Sut};
use crate::stats::{Run, percentile};

/// Prowlarr spaces upstream requests to one host 2 s apart (measured). Scenarios that are not
/// about that queue leave this much room between two requests to the same indexer.
const HOST_SPACING: Duration = Duration::from_millis(2100);

/// How long the client of a hung indexer waits in the D2 scenarios. Only the healthy indexers are
/// measured, so this only bounds the burst; it must end after the last healthy answer, or the
/// clients giving up would land inside the measurement (each burst counts the healthy answers
/// that came later, `healthy_after_hung_gave_up`).
fn hung_client_s(system: &str) -> u64 {
    if system == "prowlarr" { 3 } else { 1 }
}

/// The answer deadline in the dredgr bench configuration. The default (95 s) only shows
/// in the "never answers" failure case, where it is the whole wait; that case checks that the
/// deadline fires with the right signal, which a shorter deadline shows as well. It must stay
/// above the hang limits the failure matrix checks (stall 30 s, connect 10 s), or the
/// deadline would cut those cases first.
const DREDGR_BENCH_DEADLINE_S: u64 = 35;

/// The spare indexer (counted from 0) of the failure matrix's "connection never accepted" case:
/// in dredgr's configuration its base URL is the mock's port that never accepts connections.
const BLACKHOLE_SPARE: usize = 14;

/// The size of the torrent files every bench site serves: H1's "50 kB torrent".
const H1_TORRENT_BYTES: usize = 51_200;

/// H1's rounds: one grab per JSON indexer a round, a round every host spacing, as in B1.
const H1_ROUNDS: usize = 10;

/// Which indexers a run configures. Spare indexers serve the failure probes, one each, so that
/// one probe's back-off cannot leak into the next.
#[derive(Clone, Copy)]
pub(crate) struct Profile {
    pub(crate) json: usize,
    pub(crate) html: usize,
    pub(crate) spare: usize,
    pub(crate) spare_kind: &'static str,
    /// Indexers of the bench HTML site behind a login (`dredgrbenchlogin`), created
    /// after the spares.
    pub(crate) login: usize,
    /// dredgr's answer deadline: the bench's short one, or its default (95 s) where a
    /// row's requests may queue at one site for longer than the bench's (D5).
    pub(crate) default_deadline: bool,
    /// Every JSON and HTML indexer of a definition of its own (`dredgrbenchjson1`, ...), as a
    /// user's indexers are, rather than all of one kind sharing one (A2).
    pub(crate) own_definitions: bool,
    /// Generic Torznab indexers of the mock's Torznab site, created last.
    pub(crate) torznab: usize,
    /// Every site reached over HTTPS, on the mock's TLS listener.
    pub(crate) tls: bool,
    /// Indexers of the bench JSON site whose links go through a `download` block
    /// (`dredgrbenchdl`, row H1-dl), created after the Torznab ones.
    pub(crate) dl: usize,
    /// Native PassThePopcorn indexers of the mock's PTP-style site, created last; each
    /// site at a host of its own (`ptp_host`), as the tracker's base URL is a host.
    pub(crate) ptp: usize,
    /// Native AvistaZ indexers of the mock's AvistaZ-style site, created after the PTP
    /// ones; each site at a host of its own (`native_host`), as the tracker's paths start at its
    /// root.
    pub(crate) avistaz: usize,
    /// Native TorrentDay indexers of the mock's TorrentDay-style site, created after the
    /// AvistaZ ones; each site at a host of its own (`native_host`), as the tracker's paths start
    /// at its root.
    pub(crate) torrentday: usize,
    /// Native 1TamilMV indexers of the mock's 1TamilMV-style site, created after the TorrentDay
    /// ones; each site at a host of its own (`native_host`). dredgr's alone: Prowlarr has no such
    /// tracker.
    pub(crate) tamilmv: usize,
}

/// The baseline of 2026-11-10: 30 JSON, 30 HTML and 16 spare HTML indexers.
const BASELINE: Profile = Profile {
    json: 30,
    html: 30,
    spare: 16,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};
/// `cargo xtask bench`: the baseline's indexers.
const BENCH: Profile = BASELINE;

#[derive(Clone, Copy, PartialEq, Eq)]
enum System {
    Prowlarr,
    Dredgr,
}

#[derive(Clone)]
struct Indexer {
    id: u64,
    site: String,
    kind: &'static str,
    /// The site whose pages it serves (a second build's sites serve the first build's pages).
    pages_of: Option<String>,
}

/// A dredgr build under test. The second build of an A/B run has the tag `b`: its sites, port,
/// data directory and log are told apart by it.
struct Build {
    bin: PathBuf,
    tag: &'static str,
}

/// One system under test and the rows measured on it.
struct Ctx {
    sut: Sut,
    run: Run,
    profile: Profile,
    json: Vec<Indexer>,
    html: Vec<Indexer>,
    spare: Vec<Indexer>,
    login: Vec<Indexer>,
    torznab: Vec<Indexer>,
    dl: Vec<Indexer>,
    ptp: Vec<Indexer>,
    avistaz: Vec<Indexer>,
    torrentday: Vec<Indexer>,
    tamilmv: Vec<Indexer>,
    last_hit: HashMap<u64, Instant>,
    /// The least time between two searches of one indexer, so that none queues inside the
    /// system: [`HOST_SPACING`], or a tracker's own longer limit (PTP's 4 s, row B6; AvistaZ's
    /// 6.1 s).
    spacing: Duration,
    /// Starts the same system again (startup scenario), with its output in `log_name`.
    restart: Box<dyn Fn() -> Sut>,
    log_name: String,
    /// dredgr's binary, for its install size.
    bin: Option<PathBuf>,
    /// The system's own files and directories (program, configuration, data, definitions), to
    /// drop from the page cache before a cold start (A3).
    own: Vec<PathBuf>,
    /// `host:port` it listens on.
    listen: String,
    /// The mock's `encoding` for the site at each place of a fan-out (row Z): none,
    /// `gzip` or `br`; not set: every site plain.
    coding_of: Option<fn(usize) -> Option<&'static str>>,
}

fn mock(method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::mock_url(path), &[], body, 10).unwrap_or_else(|e| panic!("mock {method} {path}: {e}"))
}

pub(crate) fn set_site(site: &str, config: Value) {
    let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&config.to_string()));
    assert_eq!(r.status, 200, "mock rejected site config for {site}: {}", r.body);
}

/// Configure an indexer's site; its kind and the pages it serves are added.
fn configure(ix: &Indexer, mut config: Value) {
    if config.get("kind").is_none() {
        config["kind"] = json!(mock_kind(ix.kind));
    }
    if let Some(p) = &ix.pages_of {
        config["pages_of"] = json!(p);
    }
    set_site(&ix.site, config);
}

/// A position in the mock's log: what arrives later is read with `mock_log_since`. The log is
/// never cleared during a run, so that probes running in the background keep their entries.
pub(crate) fn log_mark() -> u64 {
    mock("GET", "/__mock/stats", None).json()["requests"].as_u64().expect("requests")
}

pub(crate) fn mock_log_since(mark: u64) -> Vec<Value> {
    mock("GET", &format!("/__mock/log?since={mark}"), None).json().as_array().cloned().expect("log is an array")
}

/// The mock's kind of site for an indexer kind: a Generic Torznab indexer's site is the mock's
/// Torznab site (`xml`).
fn mock_kind(kind: &str) -> &str {
    match kind {
        "torznab" => "xml",
        // The download-block sites serve the bench JSON pages, their details pages and `before`;
        // the PTP sites JSON in PTP's shape (`style`).
        "dl" | "ptp" | "avistaz" | "torrentday" | "tamilmv" => "json",
        _ => kind,
    }
}

pub(crate) fn site_name(kind: &str, i: usize, tag: &str) -> String {
    format!("{kind}{i}{tag}")
}

/// The loopback network of a kind's sites: one address per site, `127.0.<net>.<i>` (Prowlarr's
/// request spacing is per host).
fn site_net(kind: &str) -> u8 {
    match kind {
        "json" => 1,
        "html" => 2,
        "torznab" => 4,
        "dl" => 10,
        "ptp" => 11,
        "avistaz" => 13,
        "torrentday" => 15,
        "tamilmv" => 17,
        _ => 3,
    }
}

/// A native tracker's site's host: `127.0.<net>.<i>`, the next network for a second build's (tag
/// `b`): PTP's 11 and 12, AvistaZ's 13 and 14, TorrentDay's 15 and 16, 1TamilMV's 17 and 18. The mock tells these sites apart by host (the
/// trackers' paths start at the site's root).
fn native_host(kind: &str, i: usize, tag: &str) -> String {
    format!("127.0.{}.{i}", if tag.is_empty() { site_net(kind) } else { site_net(kind) + 1 })
}

/// The account the PTP indexers are configured with: dredgr's names, Prowlarr's schema names
/// (the mock asks for neither).
pub(crate) const PTP_SETTINGS: [(&str, &str, &str); 2] =
    [("apiUser", "aPIUser", "benchuser"), ("apiKey", "aPIKey", "benchapikey")];

/// Row B6's spacing between two searches of one PTP indexer: the tracker's own limit (4 s in
/// Prowlarr's implementation and dredgr's, `dredgr_native::ptp::SPACING`) and room for the jitter
/// of the system's time before its request.
const PTP_SPACING: Duration = Duration::from_millis(4500);

/// The account the AvistaZ indexers are configured with: dredgr's names are Prowlarr's schema
/// names; the mock's login takes any and hands out [`AVISTAZ_TOKEN`].
pub(crate) const AVISTAZ_SETTINGS: [(&str, &str); 3] =
    [("username", "benchuser"), ("password", "benchpass"), ("pid", "benchpid")];
const AVISTAZ_TOKEN: &str = "benchtoken";

/// Row B7's spacing: AvistaZ's own limit (6.1 s, `dredgr_native::avistaz::SPACING`, Prowlarr's
/// `RateLimit` for the family) and room for jitter.
const AVISTAZ_SPACING: Duration = Duration::from_millis(6600);

/// The mock configuration of an AvistaZ site at `host`: its login route handing out the token,
/// the token as the session every search needs (401 without, as the site), 50 torrents (the
/// tracker's page; neither system pages).
fn avistaz_site(host: &str) -> Value {
    let auth = json!({"method": "POST", "path": "api/v1/jackett/auth", "status": 200, "content_type": "application/json", "body": json!({"token": AVISTAZ_TOKEN, "expires_in": 3600}).to_string()});
    json!({"style": "avistaz", "host": host, "total": 50, "torrent_bytes": H1_TORRENT_BYTES, "routes": [auth],
        "session": {"cookie": "avistaz_unused=1", "header": ["authorization", format!("Bearer {AVISTAZ_TOKEN}")],
            "logged_out": {"status": 401, "content_type": "application/json", "body": json!({"message": "Unauthenticated."}).to_string()}}})
}

/// The cookie the TorrentDay indexers are configured with (dredgr's and Prowlarr's setting
/// `cookie`), and the part of it the mock's site takes as the session. Fake; its dashes keep it
/// from looking like a secret to the pre-push check.
pub(crate) const TORRENTDAY_COOKIE: &str = "uid=1234567; pass=dredgr-bench-fake-0000-0001";
const TORRENTDAY_PASS: &str = "pass=dredgr-bench-fake-0000-0001";

/// The mock configuration of a TorrentDay site at `host`: the cookie every request needs (a
/// redirect to `login.php` without, as the site), 100 torrents in one answer (the tracker does
/// not page).
fn torrentday_site(host: &str) -> Value {
    json!({"style": "torrentday", "host": host, "total": 100, "torrent_bytes": H1_TORRENT_BYTES,
        "session": {"cookie": TORRENTDAY_PASS, "logged_out": {"status": 302, "content_type": "text/html; charset=utf-8", "headers": [["Location", "/login.php"]], "body": ""}}})
}

/// The mock configuration of a 1TamilMV site at `host`: [`B9_TOPICS`] topics for every term, each
/// request answered after [`B9_LATENCY_MS`] and up to [`B9_JITTER_MS`] more.
fn tamilmv_site(host: &str) -> Value {
    json!({"style": "tamilmv", "host": host, "total": B9_TOPICS, "latency_ms": B9_LATENCY_MS, "jitter_ms": B9_JITTER_MS})
}

pub(crate) fn site_url(kind: &str, i: usize, tag: &str, tls: bool) -> String {
    if ["ptp", "avistaz", "torrentday", "tamilmv"].contains(&kind) {
        assert!(!tls, "the native trackers' sites are plain HTTP");
        return format!("http://{}:{}/", native_host(kind, i, tag), rig::MOCK_PORT);
    }
    let net = site_net(kind);
    let named = if kind == "html" { SITE_NAMES.lock().expect("names lock").get(&i).cloned() } else { None };
    let url = if let (true, Some(name)) = (tls, named) {
        format!("https://{name}:{}/site/{}/", rig::MOCK_TLS_PORT, site_name(kind, i, tag))
    } else if tls {
        format!("https://127.0.{net}.{i}:{}/site/{}/", rig::MOCK_TLS_PORT, site_name(kind, i, tag))
    } else {
        format!("http://127.0.{net}.{i}:{}/site/{}/", rig::MOCK_PORT, site_name(kind, i, tag))
    };
    // A Torznab site's API path (`/api`) follows its base URL, as in Prowlarr's Generic Torznab.
    if kind == "torznab" { url.trim_end_matches('/').to_string() } else { url }
}

/// The sites of a profile, in the order indexers are created (and so of their ids): JSON, HTML,
/// then the spares, which continue their kind's numbering, then the login sites, then the Torznab
/// sites, then the download-block sites, then the PTP sites, then the AvistaZ sites, then the
/// TorrentDay sites, then the 1TamilMV sites.
fn sites(p: Profile) -> Vec<(&'static str, usize)> {
    let mut out: Vec<(&str, usize)> = (1..=p.json).map(|i| ("json", i)).collect();
    out.extend((1..=p.html).map(|i| ("html", i)));
    let first = if p.spare_kind == "json" { p.json } else { p.html };
    out.extend((first + 1..=first + p.spare).map(|i| (p.spare_kind, i)));
    out.extend((1..=p.login).map(|i| ("login", i)));
    out.extend((1..=p.torznab).map(|i| ("torznab", i)));
    out.extend((1..=p.dl).map(|i| ("dl", i)));
    out.extend((1..=p.ptp).map(|i| ("ptp", i)));
    out.extend((1..=p.avistaz).map(|i| ("avistaz", i)));
    out.extend((1..=p.torrentday).map(|i| ("torrentday", i)));
    out.extend((1..=p.tamilmv).map(|i| ("tamilmv", i)));
    out
}

/// The account the login sites' indexers are configured with (the mock takes any).
pub(crate) const LOGIN_SETTINGS: [(&str, &str); 2] = [("username", "benchuser"), ("password", "bench pass&word")];

/// A page of a logged-in user without rows: the login test's logout link, as on every page of
/// the site.
const LOGGED_IN_PAGE: &str = "<html><head><title>Index</title></head><body><a href=\"index.php\">Home</a> <a href=\"logout.php\">Logout</a></body></html>";

/// The mock configuration of a login site (`dredgrbenchlogin`): the bench HTML pages with
/// `total` rows, given only with the session cookie `cookie`; without it every page redirects to
/// the login page, as the classic PHP trackers do. The login answers with the cookie and a
/// redirect to `welcome.php`, so that a request to `index.php` (the login test's page) is a
/// session check and nothing else.
pub(crate) fn login_site(cookie: &str, total: usize) -> Value {
    json!({
        "kind": "html",
        "total": total,
        "torrent_bytes": H1_TORRENT_BYTES,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Fbrowse.php"]]}},
        "routes": [
            {"method": "POST", "path": "takelogin.php", "login": true, "status": 302, "headers": [["Location", "welcome.php"]]},
            {"method": "GET", "path": "welcome.php", "needs_session": true, "body": LOGGED_IN_PAGE},
            {"method": "GET", "path": "index.php", "needs_session": true, "body": LOGGED_IN_PAGE},
            {"method": "GET", "path": "login.php", "body": "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\"><input name=\"username\"><input type=\"password\" name=\"password\"></form></body></html>"},
        ],
    })
}

/// Whether the sites of `kind` get a definition each in this profile.
fn own_definition(p: Profile, kind: &str) -> bool {
    // The login sites get a definition each (`dredgrbenchlogin1`, ...), unless
    // C2_ONE_DEFINITION=1: Prowlarr mixes up indexers of one definition.
    if kind == "login" { !one_login_definition() } else { p.own_definitions }
}

/// The bench definitions of a profile as (file name, text), with one link per site: one file per
/// kind, or one per site where the profile gives each its own (`own_definition`).
pub(crate) fn definition_files(p: Profile) -> Vec<(String, String)> {
    let all = sites(p);
    let mut out_files = Vec::new();
    for kind in ["json", "html", "login", "dl"] {
        let count = all.iter().filter(|(k, _)| *k == kind).count();
        if count == 0 {
            continue;
        }
        let name = format!("dredgrbench{kind}.yml");
        let template = std::fs::read_to_string(rig::root().join("rig/defs").join(&name)).expect("bench definition");
        let own = own_definition(p, kind);
        let files: Vec<(String, String, Vec<usize>)> = if own {
            (1..=count)
                .map(|i| (format!("dredgrbench{kind}{i}"), format!("dredgrbench{kind}{i}.yml"), vec![i]))
                .collect()
        } else {
            vec![(format!("dredgrbench{kind}"), name.clone(), (1..=count).collect())]
        };
        for (id, file, sites) in files {
            let links: String = sites.iter().map(|&i| format!("  - {}\n", site_url(kind, i, "", p.tls))).collect();
            let certificates = if own && kind == "html" {
                DEF_CERTIFICATES.lock().expect("certificates lock").get(&sites[0]).cloned()
            } else {
                None
            };
            let mut out = String::new();
            let mut replaced = false;
            for line in template.lines() {
                if line.starts_with("  - http://127.0.0.1:") {
                    out.push_str(&links);
                    replaced = true;
                } else if let Some(old) = line.strip_prefix("id: ") {
                    assert_eq!(old, format!("dredgrbench{kind}"), "{name}: unexpected id");
                    out.push_str(&format!("id: {id}\n"));
                    if let Some(list) = &certificates {
                        out.push_str("certificates:\n");
                        for t in list {
                            out.push_str(&format!("  - {t}\n"));
                        }
                    }
                } else if own && let Some(old) = line.strip_prefix("name: ") {
                    // Prowlarr keeps one of several definitions with the same name.
                    out.push_str(&format!("name: {old} {}\n", sites[0]));
                } else {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            assert!(replaced, "{name}: no link line to replace");
            out_files.push((file, out));
        }
    }
    out_files
}

/// The `certificates` of HTML sites' own definitions, by site number: set
/// before a start, read by `definition_files`. A site absent here gets none.
static DEF_CERTIFICATES: std::sync::Mutex<std::collections::BTreeMap<usize, Vec<String>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// HTML sites reached over HTTPS at a host of their own instead of `127.0.2.<n>`, by site number
/// (rows D8t, D8v): a name or an address as written in a URL (`[::1]`); set before a start, read
/// by `site_url`.
static SITE_NAMES: std::sync::Mutex<std::collections::BTreeMap<usize, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Service settings merged into dredgr's configuration file (its certificate
/// validation setting); set before a start, read by `write_dredgr_config`.
static DREDGR_SERVICE: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

/// Prowlarr's host settings (`/api/v1/config/host`) changed right after its start, before the
/// indexers are added (its proxy); set before a start, read by `Ctx::setup`.
static PROWLARR_HOST: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

/// Prowlarr's host settings (Settings, General) with `changes` merged in, put back whole and read
/// again; panics when a change did not take.
fn prowlarr_host_settings(p: &Sut, changes: &Value) -> Value {
    let mut config = api(p, "GET", "/api/v1/config/host", None).json();
    for (k, v) in changes.as_object().expect("changes are an object") {
        config[k] = v.clone();
    }
    let r = api(p, "PUT", "/api/v1/config/host", Some(&config.to_string()));
    assert!(r.status == 200 || r.status == 202, "Prowlarr refused its host settings: {} {:.400}", r.status, r.body);
    let now = api(p, "GET", "/api/v1/config/host", None).json();
    for (k, v) in changes.as_object().expect("changes are an object") {
        assert_eq!(&now[k], v, "Prowlarr's host setting {k} did not take");
    }
    now
}

/// Write the bench definitions into Prowlarr's custom definitions folder.
/// Prowlarr's own files: its install (with the .NET runtime it bundles) and its data directory
/// (database, configuration, custom definitions).
fn prowlarr_own() -> Vec<PathBuf> {
    vec![
        rig::root().join(format!("vendor/prowlarr/{}/Prowlarr", rig::pin("PROWLARR_VERSION"))),
        rig::prowlarr_data_dir(),
    ]
}

fn install_definitions(p: Profile) {
    let dir = rig::prowlarr_data_dir().join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    for (file, text) in definition_files(p) {
        std::fs::write(dir.join(&file), text).expect("write definition");
    }
}

/// C2_ONE_DEFINITION=1: the login sites share one definition in Prowlarr, as the other bench
/// sites do.
fn one_login_definition() -> bool {
    std::env::var("C2_ONE_DEFINITION").is_ok_and(|v| v == "1")
}

/// The definition a bench indexer is added with in Prowlarr: its kind's, or its own
/// (`own_definition`), named after its site's number.
fn prowlarr_definition(p: Profile, ix: &Indexer) -> String {
    if own_definition(p, ix.kind) {
        let rest = ix.site.strip_prefix(ix.kind).expect("site named after its kind");
        format!("dredgrbench{}{}", ix.kind, rest.trim_end_matches(|c: char| !c.is_ascii_digit()))
    } else {
        format!("dredgrbench{}", ix.kind)
    }
}

fn api(p: &Sut, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(
        method,
        &rig::prowlarr_url(path),
        &[("X-Api-Key", &p.key), ("Content-Type", "application/json")],
        body,
        60,
    )
    .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"))
}

/// Prowlarr's Generic Torznab item from its indexer schema: the preset of that name, where the
/// schema lists presets, else the item of that name.
fn generic_torznab(schema: &[Value]) -> Value {
    let candidates: Vec<&Value> = schema.iter().filter(|i| i["implementation"] == "Torznab").collect();
    candidates
        .iter()
        .find_map(|i| i["presets"].as_array().and_then(|p| p.iter().find(|p| p["name"] == "Generic Torznab")).cloned())
        .or_else(|| candidates.iter().find(|i| i["name"] == "Generic Torznab").map(|i| (*i).clone()))
        .expect("Generic Torznab in Prowlarr's schema")
}

fn add_indexer(p: &Sut, profile: Profile, schema: &[Value], ix: &Indexer, url: &str) -> u64 {
    let mut item = if ix.kind == "torznab" {
        generic_torznab(schema)
    } else if ix.kind == "ptp" {
        schema
            .iter()
            .find(|s| s["implementation"] == "PassThePopcorn")
            .expect("PassThePopcorn in Prowlarr's schema")
            .clone()
    } else if ix.kind == "avistaz" {
        schema.iter().find(|s| s["implementation"] == "AvistaZ").expect("AvistaZ in Prowlarr's schema").clone()
    } else if ix.kind == "torrentday" {
        schema.iter().find(|s| s["implementation"] == "TorrentDay").expect("TorrentDay in Prowlarr's schema").clone()
    } else {
        let def = prowlarr_definition(profile, ix);
        schema
            .iter()
            .find(|s| s["definitionName"] == def.as_str())
            .unwrap_or_else(|| panic!("{def} not in Prowlarr's schema"))
            .clone()
    };
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(ix.site);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(url);
        }
        if ix.kind == "torznab" && field["name"] == "apiPath" {
            field["value"] = json!("/api");
        }
        if ix.kind == "login"
            && let Some((_, v)) = LOGIN_SETTINGS.iter().find(|(n, _)| field["name"] == *n)
        {
            field["value"] = json!(v);
        }
        if ix.kind == "ptp"
            && let Some((_, _, v)) = PTP_SETTINGS.iter().find(|(_, n, _)| field["name"] == *n)
        {
            field["value"] = json!(v);
        }
        if ix.kind == "avistaz"
            && let Some((_, v)) = AVISTAZ_SETTINGS.iter().find(|(n, _)| field["name"] == *n)
        {
            field["value"] = json!(v);
        }
        if ix.kind == "torrentday" && field["name"] == "cookie" {
            field["value"] = json!(TORRENTDAY_COOKIE);
        }
    }
    let r = api(p, "POST", "/api/v1/indexer", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding {} failed: {} {:.400}", ix.site, r.status, r.body);
    r.json()["id"].as_u64().expect("indexer id")
}

/// Search terms unique over the whole run (both builds of an A/B run): the mock's log entries are
/// found by them.
pub(crate) fn token(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("{prefix}{}q", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// The order in which `n` systems take their turns in round `round`: rotated every round, so
/// that no build always goes first (after the longest idle) or always follows the other.
fn turns(n: usize, round: usize) -> impl Iterator<Item = usize> {
    (0..n).map(move |k| (k + round) % n)
}

fn sleep_until(t: Instant) {
    let now = Instant::now();
    if t > now {
        std::thread::sleep(t - now);
    }
}

/// A started system as `Ctx::setup` gets it: the running system, how to start it again, its log
/// file, dredgr's binary, its own files and its `host:port`.
type Started = (Sut, Box<dyn Fn() -> Sut>, String, Option<PathBuf>, Vec<PathBuf>, String);

impl Ctx {
    fn setup(system: System, profile: Profile, build: Option<&Build>, date: &str) -> Ctx {
        let tag = build.map_or("", |b| b.tag);
        let all = sites(profile);
        let mut indexers: Vec<Indexer> = all
            .iter()
            .enumerate()
            .map(|(n, &(kind, i))| Indexer {
                id: n as u64 + 1,
                site: site_name(kind, i, tag),
                kind,
                pages_of: (!tag.is_empty()).then(|| site_name(kind, i, "")),
            })
            .collect();
        for ix in &indexers {
            configure(
                ix,
                match ix.kind {
                    "login" => login_site(LOGIN_COOKIE, 100),
                    "dl" => dl_site(),
                    "ptp" => {
                        let i: usize = ix
                            .site
                            .trim_start_matches("ptp")
                            .trim_end_matches(|c: char| !c.is_ascii_digit())
                            .parse()
                            .expect("PTP site number");
                        json!({"style": "ptp", "host": native_host("ptp", i, tag), "total": 100, "torrent_bytes": H1_TORRENT_BYTES})
                    }
                    "avistaz" => {
                        let i: usize = ix
                            .site
                            .trim_start_matches("avistaz")
                            .trim_end_matches(|c: char| !c.is_ascii_digit())
                            .parse()
                            .expect("AvistaZ site number");
                        avistaz_site(&native_host("avistaz", i, tag))
                    }
                    "torrentday" => {
                        let i: usize = ix
                            .site
                            .trim_start_matches("torrentday")
                            .trim_end_matches(|c: char| !c.is_ascii_digit())
                            .parse()
                            .expect("TorrentDay site number");
                        torrentday_site(&native_host("torrentday", i, tag))
                    }
                    "tamilmv" => {
                        let i: usize = ix
                            .site
                            .trim_start_matches("tamilmv")
                            .trim_end_matches(|c: char| !c.is_ascii_digit())
                            .parse()
                            .expect("1TamilMV site number");
                        tamilmv_site(&native_host("tamilmv", i, tag))
                    }
                    _ => json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES}),
                },
            );
        }
        let mark = log_mark();
        let (sut, restart, log_name, bin, own, listen): Started = match system {
            System::Prowlarr => {
                let _ = std::fs::remove_dir_all(rig::prowlarr_data_dir());
                install_definitions(profile);
                let sut: Sut = rig::start_prowlarr().into();
                eprintln!(
                    "Prowlarr {} answered /ping after {:.2} s (first run, creates its database)",
                    sut.version,
                    sut.ready_after.as_secs_f64()
                );
                if let Some(changes) = PROWLARR_HOST.lock().expect("host settings lock").clone() {
                    prowlarr_host_settings(&sut, &changes);
                }
                let schema =
                    api(&sut, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
                for (ix, &(kind, i)) in indexers.iter_mut().zip(&all) {
                    ix.id = add_indexer(&sut, profile, &schema, ix, &site_url(kind, i, "", profile.tls));
                }
                // Guard: every indexer must have been tested against its own site, proving the
                // base URL selection took effect and each indexer has its own host.
                let log = mock_log_since(mark);
                for ix in &indexers {
                    assert!(
                        log.iter().any(|e| e["site"] == ix.site.as_str()),
                        "Prowlarr never contacted site {}",
                        ix.site
                    );
                }
                (
                    sut,
                    Box::new(|| rig::start_prowlarr().into()),
                    "prowlarr.log".into(),
                    None,
                    prowlarr_own(),
                    format!("127.0.0.1:{}", rig::PROWLARR_PORT),
                )
            }
            System::Dredgr => {
                let b = build.expect("a dredgr build");
                // BENCH_OLD_CONFIG=<part of a binary's path>: that build predates `definitions_url`,
                // so its configuration leaves it out.
                let old = std::env::var("BENCH_OLD_CONFIG")
                    .is_ok_and(|v| !v.is_empty() && b.bin.to_string_lossy().contains(&v));
                let config = write_dredgr_config(&all, profile, b.tag, old);
                let log = if b.tag.is_empty() { "dredgr.log".to_string() } else { format!("dredgr-{}.log", b.tag) };
                let sut = rig::start_dredgr_at(&b.bin, &config, &log);
                eprintln!(
                    "dredgr {} ({}) answered /ping after {:.3} s",
                    sut.version,
                    b.bin.display(),
                    sut.ready_after.as_secs_f64()
                );
                let own = vec![
                    b.bin.clone(),
                    config.parent().expect("config dir").to_path_buf(),
                    rig::root().join("rig/defs"),
                ];
                let listen = sut.base.trim_start_matches("http://").to_string();
                let (bin, l) = (b.bin.clone(), log.clone());
                (sut, Box::new(move || rig::start_dredgr_at(&bin, &config, &l)), log, Some(b.bin.clone()), own, listen)
            }
        };
        let json = indexers[..profile.json].to_vec();
        let html = indexers[profile.json..profile.json + profile.html].to_vec();
        let tamilmv_from = indexers.len() - profile.tamilmv;
        let torrentday_from = tamilmv_from - profile.torrentday;
        let avistaz_from = torrentday_from - profile.avistaz;
        let ptp_from = avistaz_from - profile.ptp;
        let dl_from = ptp_from - profile.dl;
        let end = dl_from - profile.torznab;
        let spare = indexers[profile.json + profile.html..end - profile.login].to_vec();
        let login = indexers[end - profile.login..end].to_vec();
        let torznab = indexers[end..dl_from].to_vec();
        let dl = indexers[dl_from..ptp_from].to_vec();
        let ptp = indexers[ptp_from..avistaz_from].to_vec();
        let avistaz = indexers[avistaz_from..torrentday_from].to_vec();
        let torrentday = indexers[torrentday_from..tamilmv_from].to_vec();
        let tamilmv = indexers[tamilmv_from..].to_vec();
        eprintln!("configured {} indexers", indexers.len());
        let run = Run {
            date: date.to_string(),
            commit: rig::git_commit(),
            system: sut.name.to_string(),
            version: sut.version.clone(),
            rows: Vec::new(),
            load: Some(rig::Load::now()),
            last_others: (0, 0.0),
            tag: tag.to_uppercase(),
            client: Some(sut.base.trim_start_matches("http://").trim_end_matches('/').to_string()),
            last_work: http::work_of(sut.base.trim_start_matches("http://").trim_end_matches('/')),
        };
        let spacing = if profile.avistaz > 0 {
            AVISTAZ_SPACING
        } else if profile.ptp > 0 {
            PTP_SPACING
        } else {
            HOST_SPACING
        };
        // TorrentDay's spacing is Prowlarr's default, `HOST_SPACING`'s 2 s.
        Ctx {
            sut,
            run,
            profile,
            json,
            html,
            spare,
            login,
            torznab,
            dl,
            ptp,
            avistaz,
            torrentday,
            tamilmv,
            last_hit: HashMap::new(),
            spacing,
            restart,
            log_name,
            bin,
            own,
            listen,
            coding_of: None,
        }
    }

    /// When this indexer's host may be hit again without queueing inside the system.
    fn free_at(&self, ix: &Indexer) -> Instant {
        self.last_hit.get(&ix.id).map_or_else(Instant::now, |t| *t + self.spacing)
    }

    /// Sleep until this indexer's host may be hit again, and count it as hit now.
    fn wait_turn(&mut self, ix: &Indexer) {
        sleep_until(self.free_at(ix));
        self.last_hit.insert(ix.id, Instant::now());
    }

    fn of(&self, kind: &str) -> &[Indexer] {
        match kind {
            "json" => &self.json,
            "torznab" => &self.torznab,
            "ptp" => &self.ptp,
            "avistaz" => &self.avistaz,
            "torrentday" => &self.torrentday,
            "tamilmv" => &self.tamilmv,
            _ => &self.html,
        }
    }

    fn feed_url(&self, ix: &Indexer, params: &str) -> String {
        format!("{}/{}/api?{params}&apikey={}", self.sut.base, ix.id, self.sut.key)
    }

    fn search(&self, ix: &Indexer, token: &str, timeout_s: u64) -> Result<Reply, String> {
        http::get(&self.feed_url(ix, &format!("t=search&q={token}")), timeout_s)
    }
}

/// The items a search of a kind's indexers gives: the sites' 100, AvistaZ's page of 50.
fn items_of(kind: &str) -> usize {
    if kind == "avistaz" { 50 } else { 100 }
}

fn items(body: &str) -> usize {
    body.matches("<item>").count()
}

/// Upstream time (mock service time) and the split of the rest, for one client request.
#[derive(Clone, Copy)]
struct Split {
    total: f64,
    upstream: f64,
    before: f64,
    after: f64,
}

fn split(reply: &Reply, entry: &Value) -> Split {
    let recv = entry["recv_us"].as_u64().expect("recv_us") as f64;
    let resp = entry["resp_us"].as_u64().expect("resp_us") as f64;
    Split {
        total: reply.total_ms(),
        upstream: (resp - recv) / 1000.0,
        before: (recv - reply.sent_us as f64) / 1000.0,
        after: (reply.done_us as f64 - resp) / 1000.0,
    }
}

fn entry_for<'a>(log: &'a [Value], token: &str) -> &'a Value {
    let mut hits = log.iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(token)));
    let first = hits.next().unwrap_or_else(|| panic!("no upstream request for token {token}"));
    assert!(hits.next().is_none(), "more than one upstream request for token {token}");
    first
}

/// B0: what one HTTP exchange costs in this rig when nothing is done behind it: the bench client
/// fetches a body of B1's answer size (150 kB) from the mock's hyper server, in rounds like B1's
/// (30 back to back, a round every host spacing), so it is B1's floor. It moves with the machine,
/// not with the system under test. Measured once per run, also in an A/B run (recorded
/// with the first build).
fn rig_floor(ctx: &mut Ctx, samples: usize) {
    let per_round = ctx.json.len().max(1);
    let url = rig::mock_url("/__mock/blob/149530");
    // One unmeasured request opens the connection.
    assert_eq!(http::get(&url, 10).expect("blob").body.len(), 149_530);
    let mut ms = Vec::with_capacity(samples);
    let start = Instant::now() + HOST_SPACING;
    for round in 0..samples.div_ceil(per_round) {
        sleep_until(start + HOST_SPACING * round as u32);
        for _ in 0..per_round.min(samples - round * per_round) {
            let r = http::get(&url, 10).expect("blob");
            assert_eq!(r.body.len(), 149_530);
            ms.push(r.total_ms());
        }
    }
    let mut warm = Vec::with_capacity(samples);
    for _ in 0..samples {
        warm.push(http::get(&url, 10).expect("blob").total_ms());
    }
    let mut extra = rounds_split(&ms, per_round);
    extra["back_to_back_p50"] = json!((percentile(&warm, 50.0) * 1000.0).round() / 1000.0);
    ctx.run.dist(
        "B",
        "B0",
        &format!("rig floor: a 150 kB answer from a server doing no work, in rounds of {per_round} like B1"),
        "ms",
        &ms,
        extra,
    );
}

/// The samples of rounds split into the first of each round (after about 2 s of idle, as an
/// app's single search meets the machine) and the others (right after another search).
fn rounds_split(samples: &[f64], per_round: usize) -> Value {
    let firsts: Vec<bool> = (0..samples.len()).map(|i| i % per_round == 0).collect();
    rounds_split_by(samples, &firsts)
}

/// `rounds_split` with each sample marked first of its round or not.
fn rounds_split_by(samples: &[f64], firsts: &[bool]) -> Value {
    let first: Vec<f64> = samples.iter().zip(firsts).filter(|(_, f)| **f).map(|(v, _)| *v).collect();
    let rest: Vec<f64> = samples.iter().zip(firsts).filter(|(_, f)| !**f).map(|(v, _)| *v).collect();
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    json!({
        "first_of_round": {"n": first.len(), "p50": r3(percentile(&first, 50.0)), "max": r3(first.iter().copied().fold(f64::MIN, f64::max))},
        "rest_p50": if rest.is_empty() { Value::Null } else { json!(r3(percentile(&rest, 50.0))) },
    })
}

/// B: client-observed time minus upstream time, for searches that do not queue. The searches
/// go in rounds: one per indexer of the kind (30), back to back, and a round every host spacing.
/// So the first search of a round meets a machine that idled about 2 s, the other 29 a warm one.
/// With two systems their rounds alternate, each one half a
/// host spacing after the other's, and which goes first changes every round (`turns`).
fn overhead(cs: &mut [Ctx], id: &str, label: &str, kind: &str, samples: usize) {
    // `BENCH_PROBE=1`: the system's exact CPU, minor faults and thread wake-ups per search, read
    // from /proc between searches (the client's extra reads sit outside the timed requests).
    overhead_probed(cs, id, label, kind, samples, std::env::var("BENCH_PROBE").is_ok_and(|v| v == "1"));
}

/// `overhead`, with or without the per-search probe.
fn overhead_probed(cs: &mut [Ctx], id: &str, label: &str, kind: &str, samples: usize, probe: bool) {
    overhead_rows(cs, &[(id, label)], kind, samples, probe, None);
}

/// How a site serves each of several interleaved rows: called with an indexer and the row its
/// next search belongs to, before the round.
type RowSite = fn(&Indexer, usize);

/// How several interleaved rows differ.
#[derive(Clone, Copy)]
enum Interleave {
    /// Each indexer's site is set for the row of its next search (`RowSite`).
    Sites(RowSite),
    /// The kind's indexers are one group a row, of equal size, in the rows' order: place i of a
    /// round searches the i-th indexer of its row's group (row PX, where a row is the route the
    /// system is configured to take to the site).
    Groups,
}

/// B rows measured together (`overhead`'s rounds): with one row, every search belongs to it; with
/// k rows, the search at place i of round r belongs to row (i + r) mod k, so the rows share every
/// round, the machine's state and its drift over the run, and each takes the first place of a
/// round in turn. `by` says how the rows differ (`Interleave`). Each row gets `samples`
/// searches. With more than one row the CPU per search comes from the probe, which must be on.
fn overhead_rows(
    cs: &mut [Ctx],
    rows: &[(&str, &str)],
    kind: &str,
    samples: usize,
    probe: bool,
    by: Option<Interleave>,
) {
    let k = rows.len();
    assert!(k == 1 || probe, "interleaved rows need the per-search probe for their CPU");
    let mark = log_mark();
    let groups = matches!(by, Some(Interleave::Groups));
    let per_round = if groups { cs[0].of(kind).len() / k } else { cs[0].of(kind).len() };
    assert!(
        !groups || per_round * k == cs[0].of(kind).len(),
        "{kind}: {} indexers are not {k} groups of one size",
        cs[0].of(kind).len()
    );
    let spacing = cs[0].spacing;
    let offset = spacing / cs.len() as u32;
    let cpu_before: Vec<u64> = cs.iter().map(|c| rig::cpu_us(c.sut.proc.pid())).collect();
    // Per system and row: (token, reply without its body, first of its round, probe, body length).
    type Sample = (String, Reply, bool, Option<[u64; 3]>, usize);
    let mut taken: Vec<Vec<Vec<Sample>>> =
        cs.iter().map(|_| rows.iter().map(|_| Vec::with_capacity(samples)).collect()).collect();
    let read_probe = |pid: u32| [rig::cpu_us(pid), rig::minor_faults(pid), rig::scheduled_ins(pid)];
    let start = Instant::now();
    for round in 0..(samples * k).div_ceil(per_round) {
        for (k_sys, n) in turns(cs.len(), round).enumerate() {
            let (c, out) = (&mut cs[n], &mut taken[n]);
            if let Some(Interleave::Sites(set)) = by {
                for (i, ix) in c.of(kind).iter().enumerate() {
                    set(ix, (i + round) % k);
                }
            }
            sleep_until(start + spacing * round as u32 + offset * k_sys as u32);
            let mut first = true;
            for i in 0..per_round {
                let row = (i + round) % k;
                if out[row].len() == samples {
                    continue;
                }
                let ix = c.of(kind)[if groups { row * per_round + i } else { i }].clone();
                c.wait_turn(&ix);
                let token = token("b");
                let before = probe.then(|| read_probe(c.sut.proc.pid()));
                let reply = c.search(&ix, &token, 30).expect("search");
                let probed = before.map(|b| {
                    let a = read_probe(c.sut.proc.pid());
                    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
                });
                let label = rows[row].1;
                assert_eq!(reply.status, 200, "{label}: status {} body {:.200}", reply.status, reply.body);
                assert_eq!(items(&reply.body), items_of(kind), "{label}: expected {} items", items_of(kind));
                // Freed before the next search: kept, every answer is read into memory the client
                // has not touched yet, and its page faults (35 a search for B1's 141 kB answer,
                // measured) count as the system's time, which B0's floor does not pay.
                let bytes = reply.body.len();
                out[row].push((token, Reply { body: String::new(), ..reply }, first, probed, bytes));
                first = false;
            }
        }
    }
    let log = mock_log_since(mark);
    for ((c, taken), before) in cs.iter_mut().zip(&taken).zip(cpu_before) {
        let cpu_ms = (rig::cpu_us(c.sut.proc.pid()) - before) as f64 / 1000.0;
        for (&(id, label), samples) in rows.iter().zip(taken) {
            let splits: Vec<Split> = samples.iter().map(|(t, r, _, _, _)| split(r, entry_for(&log, t))).collect();
            let firsts: Vec<bool> = samples.iter().map(|s| s.2).collect();
            let overheads: Vec<f64> = splits.iter().map(|s| s.total - s.upstream).collect();
            let med = |f: fn(&Split) -> f64| {
                (percentile(&splits.iter().map(f).collect::<Vec<_>>(), 50.0) * 100.0).round() / 100.0
            };
            let cpu_ms_per_search = if k == 1 {
                cpu_ms / samples.len() as f64
            } else {
                samples.iter().filter_map(|s| s.3).map(|p| p[0] as f64 / 1000.0).sum::<f64>() / samples.len() as f64
            };
            let mut extra = json!({
                "before_upstream_p50": med(|s| s.before),
                "upstream_p50": med(|s| s.upstream),
                "after_upstream_p50": med(|s| s.after),
                "response_bytes": samples[0].4,
                "cpu_ms_per_search": (cpu_ms_per_search * 100.0).round() / 100.0,
            });
            if k > 1 {
                extra["interleaved_with"] = json!(rows.iter().map(|r| r.0).filter(|r| *r != id).collect::<Vec<_>>());
            }
            let timings: Vec<Option<&str>> = samples.iter().map(|(_, r, _, _, _)| r.header("server-timing")).collect();
            stage_times(&mut extra, &timings, &splits, false);
            let split_rounds = rounds_split_by(&overheads, &firsts);
            extra["first_of_round"] = split_rounds["first_of_round"].clone();
            let first_at: Vec<usize> = (0..splits.len()).filter(|&i| firsts[i]).collect();
            let first_splits: Vec<Split> = first_at.iter().map(|&i| splits[i]).collect();
            let first_timings: Vec<Option<&str>> = first_at.iter().map(|&i| timings[i]).collect();
            let fmed = |f: fn(&Split) -> f64| {
                (percentile(&first_splits.iter().map(f).collect::<Vec<_>>(), 50.0) * 100.0).round() / 100.0
            };
            let mut first = json!({
                "before_upstream_p50": fmed(|s| s.before),
                "after_upstream_p50": fmed(|s| s.after),
            });
            stage_times(&mut first, &first_timings, &first_splits, false);
            if let Some(stages) = first.get("server_us_p50").cloned() {
                extra["first_of_round"]["server_us_p50"] = stages;
            }
            extra["first_of_round"]["before_upstream_p50"] = first["before_upstream_p50"].clone();
            extra["first_of_round"]["after_upstream_p50"] = first["after_upstream_p50"].clone();
            if probe {
                let col = |at: usize, first: bool| -> f64 {
                    let v: Vec<f64> =
                        samples.iter().filter(|s| s.2 == first).filter_map(|s| s.3).map(|p| p[at] as f64).collect();
                    percentile(&v, 50.0)
                };
                extra["probe"] = json!({
                    "first": {"cpu_us_p50": col(0, true), "minor_faults_p50": col(1, true), "scheduled_ins_p50": col(2, true)},
                    "rest": {"cpu_us_p50": col(0, false), "minor_faults_p50": col(1, false), "scheduled_ins_p50": col(2, false)},
                });
            }
            extra["rest_p50"] = split_rounds["rest_p50"].clone();
            // The slowest 1%: which search of the row, the first of its round or not, and
            // when, in seconds from the row's first search (the idle sweep runs every 15 s).
            let t0 = samples.iter().map(|s| s.1.sent_us).min().unwrap_or(0);
            let at = samples.iter().enumerate().map(|(i, (_, r, first, _, _))| json!({"search": i, "first_of_round": first, "at_s": ((r.sent_us - t0) as f64 / 1e5).round() / 10.0}));
            extra["tail"] = slowest(
                splits.iter().copied().zip(timings.iter().copied()).zip(at).map(|((s, t), a)| (s, t, a)).collect(),
            );
            c.run.dist("B", id, label, "ms", &overheads, extra);
        }
    }
}

/// The items of a feed as (release id, download link): the id from the item's details link
/// (`.../details/<id>`, the bench JSON definition's; `...details.php?id=<id>`,
/// `dredgrbenchdl`'s), the link from its enclosure, unescaped.
fn grab_links(body: &str) -> Vec<(u64, String)> {
    body.split("<item>")
        .skip(1)
        .map(|item| {
            let id = item
                .split("<comments>")
                .nth(1)
                .and_then(|c| c.split("</comments>").next())
                .and_then(|c| c.rsplit(['/', '=']).next())
                .and_then(|n| n.parse().ok());
            let link = item
                .split("<enclosure url=\"")
                .nth(1)
                .and_then(|l| l.split('"').next())
                .map(|l| l.replace("&amp;", "&"));
            match (id, link) {
                (Some(id), Some(link)) => (id, link),
                _ => panic!("an item without a details id or an enclosure: {:.400}", item),
            }
        })
        .collect()
}

/// H1: a grab through the system's download link: the link from the system's own feed, the
/// torrent (50 kB) fetched from the site by the system and handed to the client. Overhead as in
/// the B rows: client time minus the mock's service time. One search per JSON indexer first for
/// its links, then rounds like B1's (one grab per indexer, a round every host spacing, so no grab
/// waits for the host), each round a different release. Every torrent must arrive whole, and
/// each grab must reach the site exactly once.
fn grabs(cs: &mut [Ctx], rounds: usize) {
    let per_round = cs[0].json.len();
    let offset = HOST_SPACING / cs.len() as u32;
    let mut links: Vec<Vec<Vec<(u64, String)>>> = Vec::new();
    for c in cs.iter_mut() {
        let mut of_system = Vec::new();
        for ix in c.json.clone() {
            c.wait_turn(&ix);
            let reply = c.search(&ix, &token("h"), 30).expect("search for links");
            assert_eq!(reply.status, 200, "H1 links: status {} body {:.200}", reply.status, reply.body);
            let found = grab_links(&reply.body);
            assert_eq!(found.len(), 100, "H1 links: expected 100 items from {}", ix.site);
            assert!(found.len() >= rounds, "H1: fewer releases than rounds");
            of_system.push(found);
        }
        links.push(of_system);
    }
    let mark = log_mark();
    let cpu_before: Vec<u64> = cs.iter().map(|c| rig::cpu_us(c.sut.proc.pid())).collect();
    // Per system: (site, release id, reply).
    let mut replies: Vec<Vec<(String, u64, Reply)>> =
        cs.iter().map(|_| Vec::with_capacity(rounds * per_round)).collect();
    let start = Instant::now() + HOST_SPACING;
    for round in 0..rounds {
        for (k, n) in turns(cs.len(), round).enumerate() {
            let c = &mut cs[n];
            sleep_until(start + HOST_SPACING * round as u32 + offset * k as u32);
            for i in 0..per_round {
                let ix = c.json[i].clone();
                c.wait_turn(&ix);
                let (id, link) = links[n][i].get(round).expect("a release per round");
                let (reply, body) =
                    http::get_bytes(link, 30).unwrap_or_else(|e| panic!("H1 grab from {}: {e}", ix.site));
                assert_eq!(reply.status, 200, "H1 grab from {}: status {}", ix.site, reply.status);
                assert_eq!(body.len(), H1_TORRENT_BYTES, "H1 grab from {}: the torrent's size", ix.site);
                assert!(
                    body.starts_with(b"d8:announce") && body.ends_with(b"ee"),
                    "H1 grab from {}: not the torrent",
                    ix.site
                );
                replies[n].push((ix.site.clone(), *id, reply));
            }
        }
    }
    let log = mock_log_since(mark);
    for ((c, replies), before) in cs.iter_mut().zip(&replies).zip(cpu_before) {
        let cpu_ms = (rig::cpu_us(c.sut.proc.pid()) - before) as f64 / 1000.0;
        let splits: Vec<Split> = replies
            .iter()
            .map(|(site, id, reply)| {
                let path = format!("/download/{id}.torrent");
                let mut hits = log
                    .iter()
                    .filter(|e| e["site"] == site.as_str() && e["uri"].as_str().is_some_and(|u| u.ends_with(&path)));
                let entry = hits.next().unwrap_or_else(|| panic!("H1: no upstream request for {site} release {id}"));
                assert!(hits.next().is_none(), "H1: more than one upstream request for {site} release {id}");
                split(reply, entry)
            })
            .collect();
        let overheads: Vec<f64> = splits.iter().map(|s| s.total - s.upstream).collect();
        let med = |f: fn(&Split) -> f64| {
            (percentile(&splits.iter().map(f).collect::<Vec<_>>(), 50.0) * 100.0).round() / 100.0
        };
        let content_type = replies[0].2.header("content-type").unwrap_or("").to_string();
        let split_rounds = rounds_split(&overheads, per_round);
        let extra = json!({
            "before_upstream_p50": med(|s| s.before),
            "upstream_p50": med(|s| s.upstream),
            "after_upstream_p50": med(|s| s.after),
            "response_bytes": H1_TORRENT_BYTES,
            "content_type": content_type,
            "cpu_ms_per_grab": (cpu_ms / replies.len() as f64 * 100.0).round() / 100.0,
            "first_of_round": split_rounds["first_of_round"],
            "rest_p50": split_rounds["rest_p50"],
        });
        c.run.dist(
            "H",
            "H1",
            "download proxy overhead per grab, 50 kB torrent (51,200 bytes), mock latency 0",
            "ms",
            &overheads,
            extra,
        );
    }
}

/// dredgr's own stage times (`Server-Timing`) into `extra`: medians per stage in
/// microseconds (`server_us_p50`, and `server_us_p90` with `p90`), with what lies outside the
/// handler (the client, hyper writing the answer) and `head` minus the mock's own time (the
/// upstream exchange beyond the site's work). Nothing when a reply has no such header (Prowlarr).
fn stage_times(extra: &mut Value, timings: &[Option<&str>], splits: &[Split], p90: bool) {
    let stages: Vec<HashMap<String, f64>> = timings.iter().filter_map(|t| t.map(server_timing)).collect();
    if stages.is_empty() || stages.len() != timings.len() {
        return;
    }
    let mut names: Vec<String> = stages[0].keys().cloned().collect();
    names.sort();
    let mut columns: Vec<(String, Vec<f64>)> = names
        .into_iter()
        .map(|n| (n.clone(), stages.iter().map(|m| m.get(&n).copied().unwrap_or(0.0)).collect()))
        .collect();
    columns.push((
        "outside_handler".into(),
        splits.iter().zip(&stages).map(|(s, m)| s.total - m.get("total").copied().unwrap_or(0.0)).collect(),
    ));
    columns.push((
        "head_minus_site".into(),
        splits.iter().zip(&stages).map(|(s, m)| m.get("head").copied().unwrap_or(0.0) - s.upstream).collect(),
    ));
    let at = |p: f64| {
        Value::Object(columns.iter().map(|(n, v)| (n.clone(), json!((percentile(v, p) * 1000.0).round()))).collect())
    };
    extra["server_us_p50"] = at(50.0);
    if p90 {
        extra["server_us_p90"] = at(90.0);
    }
}

/// `pre;dur=0.012, hop;dur=0.004, ...` into stage name and milliseconds.
fn server_timing(v: &str) -> HashMap<String, f64> {
    v.split(',')
        .filter_map(|part| {
            let mut it = part.trim().split(';');
            let name = it.next()?.to_string();
            let dur = it.find_map(|p| p.strip_prefix("dur="))?.parse().ok()?;
            Some((name, dur))
        })
        .collect()
}

/// B4: `t=caps` back to back (one system after the other in an A/B run: alternating every request
/// would hand each one caches the other process just used).
fn caps(c: &mut Ctx) {
    let ix = c.json[0].clone();
    let url = c.feed_url(&ix, "t=caps");
    let samples: Vec<f64> = (0..500)
        .map(|_| {
            let r = http::get(&url, 10).expect("caps");
            assert_eq!(r.status, 200);
            assert!(r.body.contains("<caps>"));
            r.total_ms()
        })
        .collect();
    c.run.dist("B", "B4", "t=caps", "ms", &samples, Value::Null);
}

/// What one system does in the upstream-economy scenario.
struct Economy {
    /// C1: connection reuse on one indexer.
    c1: Indexer,
    /// C3: latency when a new connection costs 150 ms.
    c3: Indexer,
    /// F1: three apps ask for one RSS feed at once.
    f1: Indexer,
    /// C5: how the host spacing is counted when a request takes 3 s.
    c5: Indexer,
    c3_ms: Vec<f64>,
    f1_ms: Vec<f64>,
    f1_first_round: Vec<f64>,
    f1_upstream: Vec<usize>,
    c5_tokens: (String, String),
    c5_run: Option<JoinHandle<(u16, u16)>>,
}

/// C1, C3, F1 and C5 in one loop of 10 cycles of the host spacing. Each system has two slots per
/// cycle, spread evenly over it: C1 and C3 search in the first, one after the other,
/// an F1 round in the second (cycles 0 to 4), and C5 starts in the second slot of cycle 5, while
/// its 3 s answers run past slots that do not search. Each search so meets a machine that has
/// been idle for at least about 150 ms, like the B rows' searches.
fn upstream_economy(cs: &mut [Ctx]) {
    const CYCLES: usize = 10;
    const F1_ROUNDS: usize = 5;
    const C5_CYCLE: usize = 5;
    let slot = HOST_SPACING / (2 * cs.len()) as u32;
    let mark = log_mark();
    let mut econ: Vec<Economy> = cs
        .iter()
        .map(|c| Economy {
            c1: c.json[0].clone(),
            c3: c.json[2].clone(),
            f1: c.json[1].clone(),
            c5: c.json[3].clone(),
            c3_ms: Vec::new(),
            f1_ms: Vec::new(),
            f1_first_round: Vec::new(),
            f1_upstream: Vec::new(),
            c5_tokens: (token("s"), token("s")),
            c5_run: None,
        })
        .collect();
    let mut start = Instant::now();
    for (c, e) in cs.iter().zip(&econ) {
        configure(&e.c3, json!({"total": 100, "conn_setup_ms": 150}));
        configure(&e.c5, json!({"total": 100, "latency_ms": 3000}));
        for ix in [&e.c1, &e.c3, &e.f1, &e.c5] {
            start = start.max(c.free_at(ix));
        }
    }
    for cycle in 0..CYCLES {
        for (k, (c, e)) in cs.iter_mut().zip(&mut econ).enumerate() {
            sleep_until(start + HOST_SPACING * cycle as u32 + slot * (2 * k) as u32);
            c.wait_turn(&e.c1);
            assert_eq!(c.search(&e.c1, &token("c"), 30).expect("search").status, 200);
            c.wait_turn(&e.c3);
            let r = c.search(&e.c3, &token("c"), 30).expect("search");
            assert_eq!(r.status, 200);
            e.c3_ms.push(r.total_ms());
            sleep_until(start + HOST_SPACING * cycle as u32 + slot * (2 * k + 1) as u32);
            if cycle < F1_ROUNDS {
                c.wait_turn(&e.f1);
                let url = c.feed_url(&e.f1, "t=tvsearch&cat=5000&extended=1&offset=0&limit=100");
                let round_mark = log_mark();
                let mut latencies: Vec<f64> = std::thread::scope(|s| {
                    let handles: Vec<_> =
                        (0..3).map(|_| s.spawn(|| http::get(&url, 60).expect("rss").total_ms())).collect();
                    handles.into_iter().map(|h| h.join().expect("thread")).collect()
                });
                c.last_hit.insert(e.f1.id, Instant::now());
                latencies.sort_by(f64::total_cmp);
                e.f1_upstream
                    .push(mock_log_since(round_mark).iter().filter(|l| l["site"] == e.f1.site.as_str()).count());
                if cycle == 0 {
                    e.f1_first_round = latencies.iter().map(|v| v.round()).collect();
                }
                e.f1_ms.extend(latencies);
            } else if cycle == C5_CYCLE {
                c.wait_turn(&e.c5);
                let first = c.feed_url(&e.c5, &format!("t=search&q={}", e.c5_tokens.0));
                let second = c.feed_url(&e.c5, &format!("t=search&q={}", e.c5_tokens.1));
                e.c5_run = Some(std::thread::spawn(move || {
                    let a = std::thread::spawn(move || http::get(&first, 60).expect("search").status);
                    std::thread::sleep(Duration::from_millis(50));
                    let b = http::get(&second, 60).expect("search").status;
                    (a.join().expect("thread"), b)
                }));
            }
        }
    }
    for (c, e) in cs.iter_mut().zip(&mut econ) {
        let statuses = e.c5_run.take().expect("C5 started").join().expect("thread");
        assert_eq!(statuses, (200, 200));
        c.last_hit.insert(e.c5.id, Instant::now());
        configure(&e.c3, json!({"total": 100}));
        configure(&e.c5, json!({"total": 100}));
    }
    let log = mock_log_since(mark);
    for (c, e) in cs.iter_mut().zip(&econ) {
        let c1: Vec<&Value> = log.iter().filter(|l| l["site"] == e.c1.site.as_str()).collect();
        let new_conns = c1.iter().filter(|l| l["conn_req"] == 0).count();
        let sends_close = c1.iter().all(|l| {
            l["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "connection" && kv[1] == "close"))
        });
        c.run.value(
            "C",
            "C1",
            "new upstream connections per 100 searches to one indexer (2.1 s apart)",
            "connections",
            new_conns as f64 / CYCLES as f64 * 100.0,
            json!({"searches": CYCLES, "new_connections": new_conns, "sends_connection_close": sends_close}),
        );
        c.run.dist(
            "C",
            "C3",
            &format!("search latency when a new connection costs 150 ms (searches 1 to {CYCLES})"),
            "ms",
            &e.c3_ms,
            json!({"first_search_ms": e.c3_ms[0]}),
        );
        c.run.dist(
            "F",
            "F1",
            "3 clients request the same RSS feed of one indexer at once",
            "ms",
            &e.f1_ms,
            json!({"first_round_sorted_ms": e.f1_first_round, "upstream_requests_per_round": e.f1_upstream}),
        );
        let recv = |t: &str| entry_for(&log, t)["recv_us"].as_u64().unwrap() as f64;
        let gap = (recv(&e.c5_tokens.1) - recv(&e.c5_tokens.0)) / 1000.0;
        c.run.value(
            "C",
            "C5",
            "gap between two upstream requests to one host when the first takes 3 s",
            "ms",
            gap,
            json!({"reading": "about 2000 means spacing between starts with overlapping requests; 3000 or more means one at a time"}),
        );
    }
}

/// What one system's bursts of a fan-out scenario added up to.
struct FanOut {
    indexers: Vec<Indexer>,
    hung: Vec<bool>,
    fleet: Fleet,
    overheads: Vec<f64>,
    healthy: Vec<(Option<String>, Split)>,
    /// Each healthy sample's burst (counted from the first measured one), place and kind, in
    /// `healthy`'s order: where the tail comes from.
    origin: Vec<(usize, usize, &'static str)>,
    by_kind: BTreeMap<&'static str, Vec<f64>>,
    walls: Vec<f64>,
    hung_outcomes: HashMap<String, usize>,
    healthy_failures: HashMap<String, usize>,
    healthy_after_hung_gave_up: usize,
    /// CPU of the system under test, the mock and the bench client over the bursts, us.
    cpu: [u64; 3],
    /// The system's CPU in each burst, us.
    sut_bursts: Vec<u64>,
    /// Each burst's minor faults of the system, the mock's and the client's CPU in us, the
    /// machine's steal time in ms, the system's threads' times put on a core and their time
    /// runnable but waiting for one in us (whether a burst that costs the system more costs
    /// the others more too, the host took the cores or the system's threads waited).
    burst_split: Vec<[u64; 6]>,
    sut_user: u64,
    sut_sys: u64,
    sut_faults: u64,
    /// Overheads of the warm-up bursts, kept out of the row.
    warm: Vec<f64>,
    /// The system's resident memory after each burst, warm-up included, kB.
    rss: Vec<u64>,
    /// The coding of the site at each place (`Ctx::coding_of`), and the overheads and stage
    /// times (`Server-Timing`) of its healthy answers by coding.
    coding_of: Option<fn(usize) -> Option<&'static str>>,
    by_coding: BTreeMap<&'static str, Vec<(f64, Option<String>)>>,
}

/// How a fan-out's sites answer: latency and jitter in ms, by the indexer's place in the burst.
type Latency = fn(usize) -> (u64, u64);

/// D1 and D2: every site at 200 ms, no jitter.
fn flat_200(_: usize) -> (u64, u64) {
    (200, 0)
}

/// D: one request per indexer, all at once, as an app's RSS sync or search issues them. Every
/// burst starts at least one host spacing divided by the number of systems after the previous
/// burst ended (2.1 s with one system; with two the bursts alternate between them).
/// The first `warmup` bursts are measured apart (`warmup` in the row's extras), not in the row.
#[allow(clippy::too_many_arguments, reason = "each a separate knob of the scenario")]
fn fan_out(
    cs: &mut [Ctx],
    id: &str,
    label: &str,
    pick: fn(&Ctx) -> Vec<Indexer>,
    latency: Latency,
    hang_every: Option<usize>,
    warmup: usize,
    bursts: usize,
) {
    let mut fans: Vec<FanOut> = cs
        .iter()
        .map(|c| {
            let indexers = pick(c);
            let hung: Vec<bool> = (0..indexers.len()).map(|i| hang_every.is_some_and(|n| i % n == 0)).collect();
            for (i, (ix, &is_hung)) in indexers.iter().zip(&hung).enumerate() {
                let (latency_ms, jitter_ms) = latency(i);
                configure(ix, json!({"total": 100, "latency_ms": latency_ms, "jitter_ms": jitter_ms, "fault": if is_hung { "hang" } else { "none" }, "encoding": c.coding_of.and_then(|f| f(i))}));
            }
            // One client thread per indexer for all bursts: threads spawned per burst would cost
            // the bench CPU on the cores the system under test uses.
            let fleet = Fleet::new(indexers.len());
            FanOut {
                indexers,
                hung,
                fleet,
                overheads: Vec::new(),
                healthy: Vec::new(),
                origin: Vec::new(),
                by_kind: BTreeMap::new(),
                walls: Vec::new(),
                hung_outcomes: HashMap::new(),
                healthy_failures: HashMap::new(),
                healthy_after_hung_gave_up: 0,
                cpu: [0; 3],
                sut_bursts: Vec::new(),
                burst_split: Vec::new(),
                sut_user: 0,
                sut_sys: 0,
                sut_faults: 0,
                warm: Vec::new(),
                rss: Vec::new(),
                coding_of: c.coding_of,
                by_coding: BTreeMap::new(),
            }
        })
        .collect();
    let min_idle = HOST_SPACING / cs.len() as u32;
    let mut last_end: Option<Instant> = None;
    for burst in 0..warmup + bursts {
        let warm = burst < warmup;
        for n in turns(cs.len(), burst) {
            let (c, f) = (&mut cs[n], &mut fans[n]);
            if let Some(end) = last_end {
                sleep_until(end + min_idle);
            }
            for ix in &f.indexers {
                c.wait_turn(ix);
            }
            let mark = log_mark();
            let tokens: Vec<String> = f.indexers.iter().map(|_| token("d")).collect();
            let hung_s = hung_client_s(&c.run.system);
            let pids = [c.sut.proc.pid(), rig::mock_pid(), std::process::id()];
            let cpu_before = pids.map(rig::cpu_us);
            let sut_before = rig::cpu_split_ms(pids[0]);
            let faults_before = rig::minor_faults(pids[0]);
            let steal_before = steal_ms();
            let sched_before = sched_of(pids[0]);
            // Healthy indexers get the apps' own 100 s timeout, so a slow answer is measured, not lost.
            let jobs: Vec<(String, u64)> = f
                .indexers
                .iter()
                .zip(&tokens)
                .zip(&f.hung)
                .map(|((ix, token), &is_hung)| {
                    (c.feed_url(ix, &format!("t=search&q={token}")), if is_hung { hung_s } else { 100 })
                })
                .collect();
            let replies = f.fleet.run(jobs);
            let cpu_after = pids.map(rig::cpu_us);
            let sut_after = rig::cpu_split_ms(pids[0]);
            f.rss.push(rig::memory_kb(pids[0]).0);
            let first_sent = replies.iter().filter_map(|r| r.as_ref().ok()).map(|r| r.sent_us).min().unwrap_or(0);
            let healthy_done: Vec<u64> = replies
                .iter()
                .zip(&f.hung)
                .filter(|(_, h)| !**h)
                .filter_map(|(r, _)| r.as_ref().ok())
                .map(|r| r.done_us)
                .collect();
            if !warm {
                for (acc, (after, before)) in f.cpu.iter_mut().zip(cpu_after.iter().zip(cpu_before)) {
                    *acc += after - before;
                }
                f.sut_bursts.push(cpu_after[0] - cpu_before[0]);
                f.sut_user += sut_after.0 - sut_before.0;
                f.sut_sys += sut_after.1 - sut_before.1;
                let faults = rig::minor_faults(pids[0]).saturating_sub(faults_before);
                f.sut_faults += faults;
                let sched = sched_of(pids[0]);
                f.burst_split.push([
                    faults,
                    cpu_after[1] - cpu_before[1],
                    cpu_after[2] - cpu_before[2],
                    steal_ms() - steal_before,
                    sched.0.saturating_sub(sched_before.0),
                    sched.1.saturating_sub(sched_before.1) / 1000,
                ]);
                let wall_healthy = healthy_done.iter().copied().max().unwrap_or(0);
                f.walls.push((wall_healthy - first_sent) as f64 / 1000.0);
            }
            if f.hung.iter().any(|h| *h) {
                f.healthy_after_hung_gave_up +=
                    healthy_done.iter().filter(|&&d| d - first_sent > hung_s * 1_000_000).count();
            }
            last_end = Some(Instant::now());
            for ix in &f.indexers {
                c.last_hit.insert(ix.id, Instant::now());
            }
            let log = mock_log_since(mark);
            for (place, (((reply, token), &is_hung), ix)) in
                replies.iter().zip(&tokens).zip(&f.hung).zip(&f.indexers).enumerate()
            {
                if is_hung {
                    let outcome = match reply {
                        Ok(r) => format!("http {}", r.status),
                        Err(_) => format!("client gave up after {hung_s} s"),
                    };
                    *f.hung_outcomes.entry(outcome).or_default() += 1;
                    continue;
                }
                // A healthy indexer that fails is a result, counted and kept out of the overhead
                // distribution.
                let when = if warm { "warm-up: " } else { "" };
                let reply = match reply {
                    Ok(r) if r.status == 200 && items(&r.body) == 100 => r,
                    Ok(r) => {
                        *f.healthy_failures
                            .entry(format!("{when}http {} after {:.0} ms", r.status, r.total_ms()))
                            .or_default() += 1;
                        continue;
                    }
                    Err(e) => {
                        *f.healthy_failures.entry(format!("{when}{e:.80}")).or_default() += 1;
                        continue;
                    }
                };
                // The search must have reached this indexer's own site: Prowlarr sometimes sends
                // one indexer's request to another site of the same definition.
                let entry = entry_for(&log, token);
                if entry["site"] != ix.site.as_str() {
                    *f.healthy_failures.entry(format!("{when}sent to another indexer's site")).or_default() += 1;
                    continue;
                }
                let s = split(reply, entry);
                if warm {
                    f.warm.push(s.total - s.upstream);
                    continue;
                }
                f.overheads.push(s.total - s.upstream);
                // Overheads per kind of indexer: in a mixed burst, whether the cheap JSON
                // searches wait behind the HTML ones.
                f.by_kind.entry(ix.kind).or_default().push(s.total - s.upstream);
                if let Some(coding) = f.coding_of {
                    f.by_coding
                        .entry(coding(place).unwrap_or("plain"))
                        .or_default()
                        .push((s.total - s.upstream, reply.header("server-timing").map(str::to_string)));
                }
                f.healthy.push((reply.header("server-timing").map(str::to_string), s));
                f.origin.push((burst - warmup, place, ix.kind));
            }
        }
    }
    for (c, mut f) in cs.iter_mut().zip(fans) {
        for ix in &f.indexers {
            configure(ix, json!({"total": 100}));
        }
        if f.healthy_after_hung_gave_up > 0 {
            eprintln!(
                "  !!   {id}: {} healthy answers came after the hung indexers' clients gave up",
                f.healthy_after_hung_gave_up
            );
        }
        let per_burst = |ms: u64| (ms as f64 / bursts as f64 * 10.0).round() / 10.0;
        let per_burst_us = |us: u64| (us as f64 / 1000.0 / bursts as f64 * 10.0).round() / 10.0;
        let mut extra = json!({
                "bursts": bursts,
                "hung_indexers": f.hung.iter().filter(|h| **h).count(),
                "hung_outcomes": f.hung_outcomes,
                "healthy_failures": f.healthy_failures,
                // CPU of the system under test, the mock and the bench client over the bursts (the
                // D rows follow the CPU of the whole burst on shared cores); the system's
                // split into user and kernel time: the kernel's share is the sockets,
                // which no engine work changes.
                "cpu_ms_per_burst": {"system": per_burst_us(f.cpu[0]), "system_user": per_burst(f.sut_user), "system_kernel": per_burst(f.sut_sys), "mock": per_burst_us(f.cpu[1]), "client": per_burst_us(f.cpu[2])},
                // Each burst's CPU of the system under test, in order: whether the mean
                // hides a costly first burst.
                "system_cpu_ms_bursts": f.sut_bursts.iter().map(|&us| (us as f64 / 100.0).round() / 10.0).collect::<Vec<_>>(),
                // Pages the system had mapped fresh per search, healthy ones and hung alike.
                "minor_faults_per_search": (f.sut_faults as f64 / (bursts * f.indexers.len()).max(1) as f64 * 10.0).round() / 10.0,
                // Resident memory after each burst, warm-up first: where the peak is reached.
                "system_rss_mb_bursts": f.rss.iter().map(|&kb| (kb as f64 / 102.4).round() / 10.0).collect::<Vec<_>>(),
        });
        if f.hung.iter().any(|h| *h) {
            extra["healthy_after_hung_gave_up"] = json!(f.healthy_after_hung_gave_up);
        }
        if warmup > 0 && !f.warm.is_empty() {
            let r = |v: f64| (v * 100.0).round() / 100.0;
            extra["warmup"] = json!({"bursts": warmup, "n": f.warm.len(), "p50": r(percentile(&f.warm, 50.0)), "p99": r(percentile(&f.warm, 99.0)), "max": r(f.warm.iter().copied().fold(0.0, f64::max))});
        }
        if f.by_kind.len() > 1 {
            let pct = |v: &mut Vec<f64>, q: f64| {
                v.sort_by(f64::total_cmp);
                (v[((v.len() - 1) as f64 * q).round() as usize] * 100.0).round() / 100.0
            };
            extra["overhead_by_kind"] = f
                .by_kind
                .iter_mut()
                .map(|(k, v)| (k.to_string(), json!({"p50": pct(v, 0.5), "p90": pct(v, 0.9), "n": v.len()})))
                .collect::<serde_json::Map<_, _>>()
                .into();
        }
        // Overheads and the median of each server stage by the site's coding (row Z).
        if !f.by_coding.is_empty() {
            let r = |v: f64| (v * 100.0).round() / 100.0;
            let by: serde_json::Map<String, Value> = f
                .by_coding
                .iter()
                .map(|(coding, v)| {
                    let ms: Vec<f64> = v.iter().map(|(o, _)| *o).collect();
                    let stages: Vec<HashMap<String, f64>> = v.iter().filter_map(|(_, t)| t.as_deref().map(server_timing)).collect();
                    let stage = |name: &str| percentile(&stages.iter().filter_map(|m| m.get(name).copied()).collect::<Vec<_>>(), 50.0);
                    let mut one = json!({"n": ms.len(), "p50": r(percentile(&ms, 50.0)), "p90": r(percentile(&ms, 90.0)), "p99": r(percentile(&ms, 99.0))});
                    if !stages.is_empty() {
                        one["server_us_p50"] = json!({"body": (stage("body") * 1000.0).round(), "engine": (stage("engine") * 1000.0).round(), "total": (stage("total") * 1000.0).round()});
                    }
                    (coding.to_string(), one)
                })
                .collect();
            extra["overhead_by_coding"] = by.into();
        }
        // What the searches' own stages add up to per burst, next to the process's CPU: the rest
        // is the server around them (sockets, runtime, HTTP) and waiting is not in it.
        let stage_sum = |name: &str| -> f64 {
            f.healthy
                .iter()
                .filter_map(|(t, _)| t.as_deref().map(server_timing))
                .map(|m| m.get(name).copied().unwrap_or(0.0))
                .sum::<f64>()
                / bursts as f64
        };
        if f.healthy.iter().all(|(t, _)| t.is_some()) && !f.healthy.is_empty() {
            extra["stage_ms_per_burst"] = json!({"engine": (stage_sum("engine") * 10.0).round() / 10.0, "feed": (stage_sum("feed") * 10.0).round() / 10.0});
        }
        let (timings, splits): (Vec<Option<&str>>, Vec<Split>) =
            f.healthy.iter().map(|(t, s)| (t.as_deref(), *s)).unzip();
        stage_times(&mut extra, &timings, &splits, true);
        tail(&mut extra, &f, bursts);
        c.run.dist("D", id, label, "ms", &f.overheads, extra);
        c.run.dist(
            "D",
            &format!("{id}w"),
            &format!("{label}: time until the last healthy answer"),
            "ms",
            &f.walls,
            Value::Null,
        );
    }
}

/// The machine's steal time (a virtual machine's cores taken by the host), all cores, in ms (10 ms
/// ticks).
fn steal_ms() -> u64 {
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    stat.lines().next().and_then(|l| l.split_whitespace().nth(8)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 10
}

/// A process's threads summed from their `schedstat`: times put on a core, and nanoseconds spent
/// runnable but waiting for one.
fn sched_of(pid: u32) -> (u64, u64) {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return (0, 0) };
    dir.flatten().filter_map(|t| std::fs::read_to_string(t.path().join("schedstat")).ok()).fold((0, 0), |(n, w), s| {
        let f: Vec<u64> = s.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        (n + f.get(2).copied().unwrap_or(0), w + f.get(1).copied().unwrap_or(0))
    })
}

/// Where a fan-out's tail comes from: each measured burst's slowest overhead, and the
/// slowest 1% of the samples (`slowest`) with their burst, place and kind.
fn tail(extra: &mut Value, f: &FanOut, bursts: usize) {
    let mut max = vec![0.0f64; bursts];
    for ((_, s), (b, _, _)) in f.healthy.iter().zip(&f.origin) {
        max[*b] = max[*b].max(s.total - s.upstream);
    }
    extra["max_by_burst"] = json!(max.iter().map(|&m| (m * 100.0).round() / 100.0).collect::<Vec<_>>());
    let col = |i: usize, div: f64| {
        json!(f.burst_split.iter().map(|b| (b[i] as f64 / div * 10.0).round() / 10.0).collect::<Vec<_>>())
    };
    extra["bursts_split"] = json!({"system_faults": col(0, 1.0), "mock_ms": col(1, 1000.0), "client_ms": col(2, 1000.0), "steal_ms": col(3, 1.0), "system_slices": col(4, 1.0), "system_runqueue_ms": col(5, 1000.0)});
    let samples = f.healthy.iter().zip(&f.origin).map(|((t, s), &(burst, place, kind))| {
        (*s, t.as_deref(), json!({"burst": burst, "place": place, "kind": kind}))
    });
    extra["tail"] = slowest(samples.collect());
}

/// The slowest 1% of a row's samples (those at or above its p99), each with what says
/// where it was taken and the split of its time: `before` (the client's request until the site
/// has it), `head_minus_site` (the site's answer until dredgr has its head), `engine`, `feed`,
/// `after` (the site's answer sent until the client has dredgr's) and `outside_handler`.
fn slowest(mut samples: Vec<(Split, Option<&str>, Value)>) -> Value {
    let r = |v: f64| (v * 100.0).round() / 100.0;
    let n = samples.len().div_ceil(100);
    samples.sort_by(|a, b| (b.0.total - b.0.upstream).total_cmp(&(a.0.total - a.0.upstream)));
    let worst: Vec<Value> = samples
        .into_iter()
        .take(n)
        .map(|(s, t, mut at)| {
            let m = t.map(server_timing).unwrap_or_default();
            let ms = |n: &str| m.get(n).copied().unwrap_or(0.0);
            for (k, v) in [
                ("overhead", s.total - s.upstream),
                ("before", s.before),
                ("after", s.after),
                ("head_minus_site", ms("head") - s.upstream),
                ("engine", ms("engine")),
                ("feed", ms("feed")),
                ("queue", ms("queue")),
                ("outside_handler", s.total - ms("total")),
            ] {
                at[k] = json!(r(v));
            }
            at
        })
        .collect();
    json!(worst)
}

/// Client threads that live across bursts: each takes one URL per burst and answers it.
struct Fleet {
    jobs: Vec<std::sync::mpsc::Sender<(String, u64)>>,
    done: std::sync::mpsc::Receiver<(usize, Result<Reply, String>)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Fleet {
    fn new(n: usize) -> Fleet {
        let (done_tx, done) = std::sync::mpsc::channel();
        let mut jobs = Vec::with_capacity(n);
        let mut threads = Vec::with_capacity(n);
        for i in 0..n {
            let (tx, rx) = std::sync::mpsc::channel::<(String, u64)>();
            let done_tx = done_tx.clone();
            jobs.push(tx);
            threads.push(std::thread::spawn(move || {
                for (url, timeout_s) in rx {
                    if done_tx.send((i, http::get(&url, timeout_s))).is_err() {
                        return;
                    }
                }
            }));
        }
        Fleet { jobs, done, threads }
    }

    /// One request per thread, all at once; the answers in the order of `urls`.
    fn run(&self, urls: Vec<(String, u64)>) -> Vec<Result<Reply, String>> {
        assert_eq!(urls.len(), self.jobs.len());
        for (tx, job) in self.jobs.iter().zip(urls) {
            tx.send(job).expect("client thread");
        }
        let mut out: Vec<Option<Result<Reply, String>>> = (0..self.jobs.len()).map(|_| None).collect();
        for _ in 0..self.jobs.len() {
            let (i, r) = self.done.recv().expect("client thread");
            out[i] = Some(r);
        }
        out.into_iter().map(|r| r.expect("every answer")).collect()
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        self.jobs.clear();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// First answer, second answer, and the indexer status in between, for one failure probe.
type ProbeOutcome = (Result<Reply, String>, Result<Reply, String>, Value);

/// One case of the failure matrix: label, site configuration, client timeout of the first
/// request in seconds, and whether it is one of the long ones (it waits on a hang limit or the
/// deadline, idle all the while).
type Case = (&'static str, Value, u64, bool);

fn failure_cases(kind: &str) -> Vec<Case> {
    let cases: Vec<Case> = vec![
        ("upstream HTTP 500", json!({"kind": kind, "status": 500}), 120, false),
        ("upstream HTTP 503", json!({"kind": kind, "status": 503}), 120, false),
        (
            "upstream HTTP 429 with Retry-After 120",
            json!({"kind": kind, "status": 429, "retry_after_s": 120}),
            120,
            false,
        ),
        ("upstream HTTP 429 without Retry-After", json!({"kind": kind, "status": 429}), 120, false),
        ("upstream HTTP 404", json!({"kind": kind, "status": 404}), 120, false),
        ("upstream HTTP 403", json!({"kind": kind, "status": 403}), 120, false),
        ("upstream HTTP 401", json!({"kind": kind, "status": 401}), 120, false),
        ("connection reset", json!({"kind": kind, "fault": "reset"}), 120, false),
        ("body truncated", json!({"kind": kind, "fault": "truncate"}), 120, false),
        ("garbage body", json!({"kind": kind, "fault": "garbage"}), 120, false),
        ("Cloudflare-style challenge", json!({"kind": kind, "fault": "challenge"}), 120, false),
        ("site returns zero results", json!({"kind": kind, "total": 0}), 120, false),
        ("upstream never answers", json!({"kind": kind, "fault": "hang"}), 420, true),
        ("upstream stalls inside the body", json!({"kind": kind, "chunk_delay_ms": 40_000}), 420, true),
        // dredgr only: its indexer's base URL is the mock's never-accepting port.
        ("connection never accepted", json!({"kind": kind}), 420, true),
    ];
    assert_eq!(cases.len(), BLACKHOLE_SPARE + 1, "the connect case is the last one and uses spare {BLACKHOLE_SPARE}");
    cases
}

/// A failure probe on its way: which system and case, and the thread asking.
struct Probe {
    ctx: usize,
    case: usize,
    first_token: String,
    outcome: JoinHandle<ProbeOutcome>,
}

/// Start the failure matrix's long or short cases on every system, each case on its own spare
/// indexer and host, all side by side. The long ones run in the background from right after the
/// idle memory (G1) on, through B0 and part of B1: they only wait, on idle connections, so the
/// rows measured meanwhile do not see them beyond a timer firing and one answer each.
fn start_probes(cs: &mut [Ctx], long: bool) -> Vec<Probe> {
    let mut probes = Vec::new();
    for (k, c) in cs.iter_mut().enumerate() {
        let is_prowlarr = c.sut.name == "prowlarr";
        let cases = failure_cases(c.profile.spare_kind);
        assert!(cases.len() <= c.spare.len(), "not enough spare indexers for the failure matrix");
        for (n, ((_, config, timeout, is_long), ix)) in cases.into_iter().zip(c.spare.clone()).enumerate() {
            if is_long != long || (is_prowlarr && n == BLACKHOLE_SPARE) {
                continue;
            }
            c.wait_turn(&ix);
            configure(&ix, config);
            let first_token = token("x");
            let first = c.feed_url(&ix, &format!("t=search&q={first_token}"));
            let second = c.feed_url(&ix, &format!("t=search&q={}", token("x")));
            let key = c.sut.key.clone();
            let outcome = std::thread::spawn(move || {
                let first = http::get(&first, timeout);
                let status = if is_prowlarr {
                    http::request("GET", &rig::prowlarr_url("/api/v1/indexerstatus"), &[("X-Api-Key", &key)], None, 30)
                        .map(|r| r.json())
                        .unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                let second = http::get(&second, 60);
                (first, second, status)
            });
            probes.push(Probe { ctx: k, case: n, first_token, outcome });
        }
    }
    probes
}

/// X: what the client sees for each upstream failure, and what the system does upstream. Waits
/// for every probe, then records the rows in the matrix's order; then D4.
fn finish_probes(cs: &mut [Ctx], probes: Vec<Probe>, mark: u64) {
    let mut done: Vec<(usize, usize, String, ProbeOutcome)> =
        probes.into_iter().map(|p| (p.ctx, p.case, p.first_token, p.outcome.join().expect("probe thread"))).collect();
    done.sort_by_key(|(k, n, _, _)| (*k, *n));
    let log = mock_log_since(mark);
    for (k, n, first_tok, (first, second, status)) in &done {
        let c = &mut cs[*k];
        let is_prowlarr = c.sut.name == "prowlarr";
        let label = failure_cases(c.profile.spare_kind)[*n].0;
        let ix = &c.spare[*n];
        let upstream: Vec<&Value> = log.iter().filter(|e| e["site"] == ix.site.as_str()).collect();
        let for_first: Vec<&&Value> =
            upstream.iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(first_tok.as_str()))).collect();
        let gaps: Vec<f64> = for_first
            .windows(2)
            .map(|w| ((w[1]["recv_us"].as_u64().unwrap() - w[0]["recv_us"].as_u64().unwrap()) as f64 / 1000.0).round())
            .collect();
        let describe = |r: &Result<Reply, String>| match r {
            Ok(r) => json!({
                "http": r.status,
                "retry_after": r.header("Retry-After"),
                "content_type": r.header("Content-Type"),
                "items": items(&r.body),
                "body": r.body.chars().take(220).collect::<String>().replace('\n', " "),
                "ms": r.total_ms().round(),
            }),
            Err(e) => json!({"client_error": e}),
        };
        let disabled =
            status.as_array().and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id)).cloned().unwrap_or(Value::Null);
        let first_ms = first.as_ref().map(|r| r.total_ms()).unwrap_or(f64::NAN);
        c.run.value(
            "X",
            "X",
            &match label {
                "upstream never answers" if !is_prowlarr => {
                    format!("failure signal: {label} (bench deadline {DREDGR_BENCH_DEADLINE_S} s; default 95 s)")
                }
                "upstream stalls inside the body" if !is_prowlarr => {
                    format!("failure signal: {label} (40 s pauses; stall limit 30 s)")
                }
                "upstream stalls inside the body" => format!("failure signal: {label} (40 s pauses)"),
                "connection never accepted" => format!("failure signal: {label} (connect limit 10 s)"),
                _ => format!("failure signal: {label}"),
            },
            "ms",
            if first_ms.is_nan() { -1.0 } else { first_ms },
            json!({
                "first_request": describe(first),
                "upstream_requests_for_first": for_first.len(),
                "upstream_gaps_ms": gaps,
                "indexer_status_after": disabled,
                "second_request": describe(second),
                "upstream_requests_total": upstream.len(),
            }),
        );
    }

    // D4: how fast an indexer in back-off answers, and that it stays off the wire. One system
    // after the other (back to back, like B4).
    for c in cs.iter_mut() {
        let ix = c.spare[0].clone();
        let url = c.feed_url(&ix, "t=search&q=backoff");
        // The matrix above can outlast the first 60 s back-off. One unmeasured request puts the
        // indexer back into back-off if it has expired, so that every sample is a back-off answer.
        let _ = http::get(&url, 60).expect("priming request");
        let mark = log_mark();
        let mut statuses: HashMap<u16, usize> = HashMap::new();
        let samples: Vec<f64> = (0..200)
            .map(|_| {
                let r = http::get(&url, 10).expect("back-off answer");
                *statuses.entry(r.status).or_default() += 1;
                r.total_ms()
            })
            .collect();
        let upstream = mock_log_since(mark).iter().filter(|e| e["site"] == ix.site.as_str()).count();
        c.run.dist("D", "D4", "answer from an indexer in back-off", "ms", &samples, json!({"statuses": statuses.iter().map(|(k, v)| (k.to_string(), *v)).collect::<HashMap<_, _>>(), "upstream_requests": upstream}));
    }
}

/// The warm starts with the bench's indexers: process start to `/ping` (A0) and to the first
/// successful `t=caps` (A1).
const A1_ROWS: StartRows<'static> = StartRows { ping: "A0", caps: "A1", all_ids: &[], fresh_store: false };

/// A system to start again and again: its rows, how to start it, and the file its output goes to.
struct Restart<'a> {
    run: &'a mut Run,
    start: &'a dyn Fn() -> Sut,
    log_name: &'a str,
    /// Its own files and directories and its `host:port`, for the cold starts (A3).
    own: &'a [PathBuf],
    listen: &'a str,
}

/// The rows of a startup scenario, process start to `/ping` (`ping`) and to the first
/// successful `t=caps` (`caps`): A0 and A1 with the bench's indexers, A0-500 and A2 with 500.
struct StartRows<'a> {
    ping: &'a str,
    caps: &'a str,
    /// Also time, after the first caps, until every one of these indexers has answered `t=caps`
    /// (asked one after the other): what is left of the start for the rest of them.
    all_ids: &'a [u64],
    /// dredgr only: its data directory removed before every start, so each start creates the
    /// store and writes every indexer's row (a first start after install); otherwise the
    /// starts reuse the store the setup start wrote and write nothing.
    fresh_store: bool,
}

/// One `Restart` per system from the parts of its `Ctx`.
fn restarts_of<'a>(
    runs: &'a mut [Run],
    starts: &'a [Box<dyn Fn() -> Sut>],
    logs: &'a [String],
    owns: &'a [(Vec<PathBuf>, String)],
) -> Vec<Restart<'a>> {
    runs.iter_mut()
        .zip(starts)
        .zip(logs)
        .zip(owns)
        .map(|(((run, start), log_name), (own, listen))| Restart { run, start: start.as_ref(), log_name, own, listen })
        .collect()
}

/// Ask for `t=caps` every 5 ms until it answers; what the polls saw on the way, for outliers.
fn first_caps(p: &Sut, first_caps_path: &str, started: Instant) -> Vec<String> {
    let url = format!("{}{first_caps_path}&apikey={}", p.base, p.key);
    let mut seen: Vec<String> = Vec::new();
    loop {
        let outcome = match http::get(&url, 5) {
            Ok(r) if r.status == 200 && r.body.contains("<caps>") => return seen,
            Ok(r) => format!("http {} {:.160}", r.status, r.body.replace('\n', " ")),
            Err(e) => format!("error {e:.80}"),
        };
        if seen.last().is_none_or(|last| !last.ends_with(&outcome)) {
            seen.push(format!("{:.0} ms: {outcome}", started.elapsed().as_secs_f64() * 1000.0));
        }
        assert!(started.elapsed() < Duration::from_secs(180), "caps never answered after restart: {seen:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A0 and A1 (or A0-500 and A2): start each system `iterations` times (alternating between
/// systems) and time `/ping` and the first successful `t=caps`. The extras count the requests
/// that reached the mock during each start (from process start until the last caps answered).
fn startup(systems: &mut [Restart], configured: usize, first_caps_path: &str, iterations: usize, rows: StartRows) {
    struct Times {
        to_ping: Vec<f64>,
        to_caps: Vec<f64>,
        to_all_caps: Vec<f64>,
        upstream: Vec<usize>,
        // What the caps poll saw over time in the slowest iteration, to explain outliers.
        slowest: (f64, Vec<String>),
    }
    let mut times: Vec<Times> = systems
        .iter()
        .map(|_| Times {
            to_ping: Vec::new(),
            to_caps: Vec::new(),
            to_all_caps: Vec::new(),
            upstream: Vec::new(),
            slowest: (0.0, Vec::new()),
        })
        .collect();
    for i in 0..iterations {
        for (s, t) in systems.iter_mut().zip(&mut times) {
            if rows.fresh_store {
                assert_eq!(s.run.system, "dredgr", "only dredgr's store can be started fresh");
                let data = dredgr_data_dir(s.own);
                std::fs::remove_dir_all(&data).unwrap_or_else(|e| panic!("remove {}: {e}", data.display()));
            }
            let mark = log_mark();
            let started = Instant::now();
            let p = (s.start)();
            let seen = first_caps(&p, first_caps_path, started);
            let caps_ms = started.elapsed().as_secs_f64() * 1000.0;
            t.to_caps.push(caps_ms);
            t.to_ping.push(p.ready_after.as_secs_f64() * 1000.0);
            if !rows.all_ids.is_empty() {
                for id in rows.all_ids {
                    let r = http::get(&format!("{}/{id}/api?t=caps&apikey={}", p.base, p.key), 60).expect("caps");
                    assert!(
                        r.status == 200 && r.body.contains("<caps>"),
                        "caps of indexer {id} after the first: {} {:.200}",
                        r.status,
                        r.body
                    );
                }
                t.to_all_caps.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            t.upstream.push(mock_log_since(mark).len());
            drop(p);
            let stem = s.log_name.trim_end_matches(".log");
            let _ =
                std::fs::copy(rig::run_dir().join(s.log_name), rig::run_dir().join(format!("{stem}-startup-{i}.log")));
            if caps_ms > t.slowest.0 {
                t.slowest = (caps_ms, seen);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    for (s, t) in systems.iter_mut().zip(times) {
        s.run.dist(
            "A",
            rows.ping,
            &format!("process start to first /ping answer, {configured} indexers configured"),
            "ms",
            &t.to_ping,
            Value::Null,
        );
        let mut extra = json!({"all_ms": t.to_caps.iter().map(|v| v.round()).collect::<Vec<_>>(), "slowest_iteration_saw": t.slowest.1, "upstream_requests_per_start": t.upstream});
        if !t.to_all_caps.is_empty() {
            let r1 = |x: f64| (x * 10.0).round() / 10.0;
            extra["all_caps"] = json!({
                "indexers": rows.all_ids.len(),
                "p50_ms": r1(percentile(&t.to_all_caps, 50.0)),
                "max_ms": r1(t.to_all_caps.iter().copied().fold(f64::MIN, f64::max)),
                "all_ms": t.to_all_caps.iter().map(|v| v.round()).collect::<Vec<_>>(),
            });
        }
        s.run.dist(
            "A",
            rows.caps,
            &format!("process start to first successful t=caps, {configured} indexers configured"),
            "ms",
            &t.to_caps,
            extra,
        );
    }
}

/// A3: a start with a cold page cache. Each system is started once warm to learn the files it
/// maps or holds open (shared libraries among them); then, `iterations` times, alternating
/// between systems, those files and its own directories are dropped from the page cache
/// (`rig::evict`: no privileges, so pages another running process maps stay cached, as on a
/// machine that has just booted) and the start is timed: exec to the first accepted TCP
/// connection (A3; polled every millisecond), to `/ping` (A3-ping) and to the first successful
/// `t=caps` (A3-caps). The extras say how cold each start was: what was dropped, what stayed
/// cached, and what the process read from the disk until its first caps.
fn cold_startup(systems: &mut [Restart], configured: usize, first_caps_path: &str, iterations: usize) {
    #[derive(Default)]
    struct Times {
        to_listen: Vec<f64>,
        to_ping: Vec<f64>,
        to_caps: Vec<f64>,
        read_mb: Vec<f64>,
        left_kb: Vec<u64>,
        upstream: Vec<usize>,
        files: Vec<PathBuf>,
        evicted_mb: f64,
        kept: Vec<(String, u64)>,
    }
    let mut times: Vec<Times> = systems.iter().map(|_| Times::default()).collect();
    for (s, t) in systems.iter_mut().zip(&mut times) {
        let p = (s.start)();
        first_caps(&p, first_caps_path, Instant::now());
        let mut files = rig::files_of(p.proc.pid());
        drop(p);
        files.extend(rig::files_under(s.own));
        files.sort();
        files.dedup();
        t.files = files;
        std::thread::sleep(Duration::from_millis(500));
    }
    for i in 0..iterations {
        for (s, t) in systems.iter_mut().zip(&mut times) {
            let (total, left, kept) = rig::evict(&t.files);
            t.evicted_mb = total as f64 / 1_048_576.0;
            t.left_kb.push(left / 1024);
            if i == 0 {
                t.kept = kept;
            }
            let addr: std::net::SocketAddr = s.listen.parse().expect("listen address");
            let mark = log_mark();
            let started = Instant::now();
            let poller = std::thread::spawn(move || {
                loop {
                    if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_ok() {
                        return started.elapsed();
                    }
                    assert!(started.elapsed() < Duration::from_secs(180), "{addr} never accepted a connection");
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let p = (s.start)();
            first_caps(&p, first_caps_path, started);
            t.to_caps.push(started.elapsed().as_secs_f64() * 1000.0);
            t.to_ping.push(p.ready_after.as_secs_f64() * 1000.0);
            t.read_mb.push(rig::storage_read_bytes(p.proc.pid()) as f64 / 1_048_576.0);
            t.to_listen.push(poller.join().expect("connect poller").as_secs_f64() * 1000.0);
            t.upstream.push(mock_log_since(mark).len());
            drop(p);
            let stem = s.log_name.trim_end_matches(".log");
            let _ = std::fs::copy(rig::run_dir().join(s.log_name), rig::run_dir().join(format!("{stem}-cold-{i}.log")));
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    for (s, t) in systems.iter_mut().zip(times) {
        let extra = json!({
            "files": t.files.len(),
            "dropped_mb": r1(t.evicted_mb),
            "still_cached_kb_per_start": t.left_kb,
            "still_cached_first_start": t.kept,
            "read_from_disk_mb_per_start": t.read_mb.iter().map(|&v| r1(v)).collect::<Vec<_>>(),
            "all_ms": t.to_listen.iter().map(|&v| r1(v)).collect::<Vec<_>>(),
        });
        s.run.dist("A", "A3", &format!("process start to listening socket (first accepted connection), cold page cache, {configured} indexers configured"), "ms", &t.to_listen, extra);
        s.run.dist(
            "A",
            "A3-ping",
            &format!("process start to first /ping answer, cold page cache, {configured} indexers configured"),
            "ms",
            &t.to_ping,
            Value::Null,
        );
        let extra = json!({"all_ms": t.to_caps.iter().map(|v| v.round()).collect::<Vec<_>>(), "upstream_requests_per_start": t.upstream});
        s.run.dist(
            "A",
            "A3-caps",
            &format!("process start to first successful t=caps, cold page cache, {configured} indexers configured"),
            "ms",
            &t.to_caps,
            extra,
        );
    }
}

/// `cargo xtask baseline startup`: only the startup scenario, on the data directory the last full
/// baseline run left behind. Appends its two rows to the log.
pub fn startup_only() {
    rig::ensure_contained();
    assert!(rig::prowlarr_data_dir().join("prowlarr.db").exists(), "run a full `cargo xtask baseline` first");
    let _mock = rig::start_mock();
    let mut run = Run {
        date: chrono_free_date(),
        commit: rig::git_commit(),
        system: "prowlarr".into(),
        version: rig::pin("PROWLARR_VERSION"),
        rows: Vec::new(),
        load: None,
        last_others: (0, 0.0),
        tag: String::new(),
        client: None,
        last_work: Default::default(),
    };
    // Indexer ids are assigned in creation order, JSON indexers first, so the last JSON indexer
    // has the id of the JSON count. It takes part in no failure scenario (see `run_systems`).
    let p = BASELINE;
    let start = || -> Sut { rig::start_prowlarr().into() };
    let (own, listen) = (prowlarr_own(), format!("127.0.0.1:{}", rig::PROWLARR_PORT));
    startup(
        &mut [Restart { run: &mut run, start: &start, log_name: "prowlarr.log", own: &own, listen: &listen }],
        p.json + p.html + p.spare,
        &format!("/{}/api?t=caps", p.json),
        12,
        A1_ROWS,
    );
    run.append("Startup scenario only, on the data directory of the previous full baseline run.");
}

pub fn run() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let date = chrono_free_date();
    let runs = run_systems(vec![Ctx::setup(System::Prowlarr, BASELINE, None, &date)], Part::All);
    let runs = with_own_starts(runs, &[(System::Prowlarr, None)]);
    for run in &runs {
        run.append(
            &format!(
                "Baseline of the pinned Prowlarr, default configuration, against `dredgr-mock` on loopback inside the rig namespace. \
                 {}-core machine, nothing pinned to cores in this run except in D7. D6, G1-200 and G2-200: a second start with 200 indexers. \
                 D7-B2, D7-D1 and D7-D1w: a third start with 60 indexers on one core alone (the bench client and the mock on the other cores).",
                rig::cores()
            ),
        );
    }
}

/// The bench's note; the machine's core count read at run time.
fn bench_note() -> String {
    format!(
        "`cargo xtask bench`: the bench scenarios against `dredgr-mock` on loopback inside the rig namespace. \
         30 JSON and 30 HTML indexers plus 16 HTML ones for the failure probes, as in the baseline. \
         D6, G1-200 and G2-200: a second start with 100 JSON and 100 HTML indexers. \
         D7-B2, D7-D1 and D7-D1w: a third start with 30 JSON and 30 HTML indexers, the system on one core alone \
         (the bench client and the mock on the other cores). \
         {}-core machine, nothing else pinned to cores.",
        rig::cores()
    )
}

/// `cargo xtask bench [dredgr|b|b3|c2|d5|d6|d7|f2|h1|prowlarr|both|c2-prowlarr|d5-prowlarr|...]`: dredgr alone by
/// default. Prowlarr's rows change only with its pin or the rig, so it is measured again only when
/// asked; the summary compares dredgr with the latest Prowlarr rows in the log. `b3` and
/// `b3-prowlarr`: only B3 (a start with 30 Generic Torznab indexers); `b6` and `b6-prowlarr`: only
/// B6 (a start with 30 native PassThePopcorn indexers); `b7` and `b7-prowlarr`: only B7 (a start
/// with 30 native AvistaZ indexers); `b8` and `b8-prowlarr`: only B8 (a start with 30 native
/// TorrentDay indexers); `c2` and
/// `c2-prowlarr`: only C2 (a start with three login sites); `d5` and
/// `d5-prowlarr`: only D5 (a start with two sites answering 429); `d6` and
/// `d6-prowlarr`: only D6 and its G rows (a start with 200 indexers); `d7` and `d7-prowlarr`: only
/// D7 (a start on one core); `d8` and `d8-prowlarr`: only D8 (a start with five HTTPS sites,
/// certificates the system must refuse); `d8t` and `d8t-prowlarr`: only D8t (the definitions'
/// `certificates` exceptions, a start with one HTTPS site per case); `d8v` and `d8v-prowlarr`: only
/// D8v (the certificate validation setting, per host kind; dredgr: the direct cases, a start per
/// setting); `d9` and `d9-prowlarr`: only D9 (compressed answers, a start with one site per case); `h1` and `h1-prowlarr`: only H1 (a start with 30 JSON indexers); `h1dl` and `h1dl-prowlarr`: only H1-dl (a start with 30 download-block indexers);
/// `px` and `px-prowlarr`: only the proxy rows (B1-px-direct, B1-px-http, B1-px-socks5; a start
/// with 90 JSON indexers, 30 per route);
/// `tls` and `tls-prowlarr`: only the HTTPS rows (B1-tls, B2-tls, B1-tls-resumed, B1-tls-full,
/// C1-tls, C3-tls, C3-tls-idle; a start with 60 HTTPS sites);
/// `z` and `z-prowlarr`: only the compression rows (B1 and B2 plain, gzip and br, D1-z, G2-z; a
/// start with 30 JSON and 30 HTML indexers);
/// `e`: only E1, E2 and E1-hang (a start with 50 indexers; dredgr at its default deadline);
/// `e-prowlarr`: only E1 and E1-hang (Prowlarr's search API streams nothing).
/// BENCH_NO_LOG=1: rows printed, not appended. BENCH_ROWS_OUT=<file>: the rows also written there.
pub fn bench(which: &str) -> bool {
    let mut b_only = false;
    let main_only = which == "d1";
    // A row of its own start alone: D6 or D7.
    let mut alone: Option<&str> = None;
    let systems: &[System] = match which {
        "" | "dredgr" | "d1" => &[System::Dredgr],
        "b" => {
            b_only = true;
            &[System::Dredgr]
        }
        "a2" | "a3" | "b3" | "b6" | "b7" | "b8" | "b9" | "c2" | "d5" | "d6" | "d7" | "d8" | "d8t" | "d8v" | "d9"
        | "e" | "f2" | "h1" | "h1dl" | "px" | "tls" | "z" | "s" => {
            alone = Some(which);
            &[System::Dredgr]
        }
        "a2-prowlarr" | "a3-prowlarr" | "b3-prowlarr" | "b6-prowlarr" | "b7-prowlarr" | "b8-prowlarr"
        | "c2-prowlarr" | "d5-prowlarr" | "d6-prowlarr" | "d7-prowlarr" | "d8-prowlarr" | "d8t-prowlarr"
        | "d8v-prowlarr" | "d9-prowlarr" | "e-prowlarr" | "f2-prowlarr" | "h1-prowlarr" | "h1dl-prowlarr"
        | "px-prowlarr" | "tls-prowlarr" | "z-prowlarr" => {
            alone = which.split('-').next();
            &[System::Prowlarr]
        }
        "prowlarr" => &[System::Prowlarr],
        "both" => &[System::Prowlarr, System::Dredgr],
        other => {
            eprintln!(
                "unknown bench target `{other}`: use dredgr (default), b (dredgr's B rows only), d1 (the main start alone), a2, a3, b3, b6, b7, b8, b9 (dredgr's alone), c2, d5, d6, d7, d8, d8t, d8v, d9, e, f2, h1, h1dl, px, tls, z, prowlarr, both, a2-prowlarr, a3-prowlarr, b3-prowlarr, b6-prowlarr, b7-prowlarr, b8-prowlarr, c2-prowlarr, d5-prowlarr, d6-prowlarr, d7-prowlarr, d8-prowlarr, d8t-prowlarr, d8v-prowlarr, d9-prowlarr, e-prowlarr, f2-prowlarr, h1-prowlarr, h1dl-prowlarr, px-prowlarr, tls-prowlarr, s, z or z-prowlarr"
            );
            return false;
        }
    };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    // A build other than target/release (DREDGR_BIN: a saved or profile-guided one) is named in
    // the run's note, so its rows are not read as the committed build's.
    let note = match std::env::var("DREDGR_BIN") {
        Ok(bin) => format!("{} Binary under test: `{bin}` (DREDGR_BIN), not target/release.", bench_note()),
        Err(_) => bench_note(),
    };
    let note = if std::env::var("BENCH_PROBE").is_ok_and(|v| v == "1") {
        format!("{note} Probe run (BENCH_PROBE=1): /proc read around every B search.")
    } else {
        note
    };
    let note = if b_only {
        format!("{note} B rows only (`cargo xtask bench b`), for working on the local overhead; G1 as usual.")
    } else {
        note
    };
    let note = if main_only {
        format!(
            "{note} The main start alone (`cargo xtask bench d1`): its rows through D2, X, D4 and G2, without the restarts and the starts of their own."
        )
    } else {
        note
    };
    let note = match alone {
        Some("a2") => format!(
            "{note} A2 and its G row only (`cargo xtask bench {which}`), on a start with 250 JSON and 250 HTML indexers, each of a definition of its own. dredgr's A0-500 and A2 starts reuse the store its first start wrote (nothing written); A0-500-fresh and A2-fresh start on an empty data directory each time (the store created, all 500 rows written)."
        ),
        Some("a3") => format!(
            "{note} A0, A1, A3, A3-ping and A3-caps only (`cargo xtask bench {which}`): ten warm starts, then ten with the system's files dropped from the page cache, on the bench's 76 indexers."
        ),
        Some("b3") => format!(
            "{note} B3 and B3-paged only (`cargo xtask bench {which}`), on a start with 30 Generic Torznab indexers of the mock's Torznab site."
        ),
        Some("b6") => format!(
            "{note} B6 only (`cargo xtask bench {which}`), on a start with 30 native PassThePopcorn indexers of the mock's PTP-style site (`style` `ptp`: 100 torrents in 40 films), each at a host of its own; rounds of 30 every 4.5 s (the tracker's own limit is 4 s)."
        ),
        Some("b7") => format!("{note} B7 only (`cargo xtask bench {which}`), {B7_NOTE}"),
        Some("b8") => format!("{note} B8 only (`cargo xtask bench {which}`), {B8_NOTE}"),
        Some("b9") => format!("{note} B9 only (`cargo xtask bench {which}`), {B9_NOTE}"),
        Some("c2") => format!(
            "{note} C2 only (`cargo xtask bench {which}`), on a start with three indexers of the login site (`rig/defs/dredgrbenchlogin.yml`), {}.",
            if one_login_definition() {
                "all three of one definition in Prowlarr (C2_ONE_DEFINITION=1)"
            } else {
                "each of a definition of its own in Prowlarr"
            }
        ),
        Some("d5") => format!("{note} D5 only (`cargo xtask bench {which}`), on a start with one HTML site per case."),
        Some("d6") => format!("{note} D6 and its G rows only (`cargo xtask bench {which}`)."),
        Some("d8") => format!(
            "{note} D8 only (`cargo xtask bench {which}`), on a start with one HTTPS site per certificate case (the mock's TLS listener; the rig CA through SSL_CERT_FILE)."
        ),
        Some("d8t") => format!(
            "{note} D8t only (`cargo xtask bench {which}`), on a start with one HTTPS site per case, each of an HTML definition of its own whose `certificates` name the case's thumbprints (the mock's TLS listener; the rig CA through SSL_CERT_FILE)."
        ),
        Some("d8v") if which == "d8v" => format!(
            "{note} D8v only (`cargo xtask bench {which}`): one start per certificate validation setting (`certificate_validation` in the configuration file), each with one HTTPS site per direct case, all of one HTML definition, each with a certificate the system's trust refuses (dredgr has no HTTP proxy: the proxied cases are Prowlarr's alone)."
        ),
        Some("d8v") => format!(
            "{note} D8v only (`cargo xtask bench {which}`), on a start with one HTTPS site per case and setting, all of one HTML definition, reached at the case's host directly or through the mock as the system's HTTP proxy (`CONNECT`), each with a certificate the system's trust refuses."
        ),
        Some("d9") => format!(
            "{note} D9 only (`cargo xtask bench {which}`), on a start with one JSON or HTML site per case, its pages and torrent files sent with the case's Content-Encoding whatever the request asked for."
        ),
        Some("e") if which == "e" => format!(
            "{note} E1, E2 and E1-hang only (`cargo xtask bench {which}`), on a start with 25 JSON and 25 HTML indexers, each of a definition of its own, dredgr at its default deadline (95 s): one aggregate search over all 50 (`/dredgr/v1/search`; E1 and E1-hang answered as JSON through Prowlarr's column's client, E2 as server-sent events through the lean client timing each piece)."
        ),
        Some("e") => format!(
            "{note} E1 and E1-hang only (`cargo xtask bench {which}`), on a start with 25 JSON and 25 HTML indexers, each of a definition of its own: one aggregate search over all 50 (Prowlarr: `/api/v1/search`)."
        ),
        Some("f2") => {
            format!("{note} F2 only (`cargo xtask bench {which}`), on a start with three JSON and one HTML indexer.")
        }
        Some("h1") => {
            format!("{note} H1 only (`cargo xtask bench {which}`), on a start with the 30 JSON indexers alone.")
        }
        Some("h1dl") => format!(
            "{note} H1-dl and H1-dl-total only (`cargo xtask bench {which}`), on a start with 30 indexers of `dredgrbenchdl` (the bench JSON site, its links through a download block: before POST, the details page, a selector, the file), each grab of a round started 70 ms after the previous."
        ),
        Some("px") => format!(
            "{note} The proxy rows only (`cargo xtask bench {which}`: B1-px-direct, B1-px-http, B1-px-socks5, the three interleaved in every round), on a start with 90 indexers of the bench JSON site over plain HTTP, 30 straight, 30 through the mock's HTTP proxy and 30 through its SOCKS5 proxy, both asking a user name and password; per-search probe on."
        ),
        Some("tls") => format!(
            "{note} The TLS rows only (`cargo xtask bench {which}`: B1-tls, B2-tls, B1-tls-resumed, B1-tls-full, C1-tls, C3-tls, C3-tls-idle), on a start with the 30 JSON and 30 HTML indexers, every site over HTTPS on the mock's TLS listener (ECDSA P-256 certificates of the rig CA); per-search probe on."
        ),
        Some("z") => format!(
            "{note} The compression rows only (`cargo xtask bench {which}`: B1 and B2 with the sites' pages plain, gzip (level 6) and br (quality 5, window 22), the three interleaved in every round; D1-z, a fan-out over sites of the three codings; G2-z), on a start with the 30 JSON and 30 HTML indexers over plain HTTP; per-search probe on in the B rows."
        ),
        Some("s") => format!(
            "{note} B2's steady state only (`cargo xtask bench {which}`): B2 in windows of 500 searches one after another (S_WINDOWS), on a start with the 30 HTML indexers over plain HTTP; per-search probe on."
        ),
        Some(_) => format!("{note} D7 only (`cargo xtask bench {which}`)."),
        None => note,
    };
    for &system in systems {
        let started = Instant::now();
        let build = Build { bin: rig::dredgr_bin(), tag: "" };
        let sut = [(system, (system == System::Dredgr).then_some(&build))];
        let runs = if let Some(row) = alone {
            match row {
                "a2" => many_at_start(&sut, &chrono_free_date()),
                "a3" => cold_only(&sut, &chrono_free_date()),
                "b3" => passthrough_only(&sut, &chrono_free_date()),
                "b6" => native_only(&sut, &chrono_free_date()),
                "b7" => avistaz_only(&sut, &chrono_free_date()),
                "b8" => torrentday_only(&sut, &chrono_free_date()),
                "b9" => tamilmv_only(&sut, &chrono_free_date()),
                "c2" => login_only(&sut, &chrono_free_date()),
                "d5" => retry_burst(&sut, &chrono_free_date()),
                "d6" => many_indexers(&sut, &chrono_free_date()),
                "d8" => cert_failures(&sut, &chrono_free_date()),
                "d8t" => cert_exceptions(&sut, &chrono_free_date()),
                "d8v" => cert_validation(&sut, &chrono_free_date()),
                "d9" => encodings(&sut, &chrono_free_date()),
                "e" => aggregate_only(&sut, &chrono_free_date()),
                "f2" => paging_only(&sut, &chrono_free_date()),
                "h1" => grab_only(&sut, &chrono_free_date()),
                "h1dl" => grab_dl_only(&sut, &chrono_free_date()),
                "px" => proxy_speed(&sut, &chrono_free_date()),
                "tls" => tls_speed(&sut, &chrono_free_date()),
                "z" => compressed_speed(&sut, &chrono_free_date()),
                "s" => steady_only(&sut, &chrono_free_date()),
                _ => one_core(&sut, &chrono_free_date()),
            }
        } else {
            let ctx = Ctx::setup(system, BENCH, sut[0].1, &chrono_free_date());
            let runs = run_systems(
                vec![ctx],
                if b_only {
                    Part::B
                } else if main_only {
                    Part::Main
                } else {
                    Part::All
                },
            );
            if b_only || main_only { runs } else { with_own_starts(runs, &sut) }
        };
        let previous = crate::summary::load_log(&rig::bench_log());
        for run in &runs {
            // BENCH_ROWS_OUT=<file>: the rows also written there, one JSON object a line (the
            // rounds of `bench --ab`).
            if let Ok(out) = std::env::var("BENCH_ROWS_OUT") {
                use std::io::Write as _;
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&out)
                    .unwrap_or_else(|e| panic!("{out}: {e}"));
                for r in &run.rows {
                    writeln!(f, "{}", crate::stats::scrub_api_keys(&serde_json::to_string(r).expect("row")))
                        .expect("write BENCH_ROWS_OUT");
                }
            }
            // BENCH_NO_LOG=1: a trial of a new scenario, printed above and appended nowhere (the
            // log is append-only).
            if std::env::var("BENCH_NO_LOG").is_ok_and(|v| v == "1") {
                eprintln!("BENCH_NO_LOG=1: {} {} rows not appended", run.rows.len(), run.system);
                for r in &run.rows {
                    eprintln!(
                        "  {} {}: p50 {} p90 {} p99 {} {} (n {}) {}",
                        r.id, r.scenario, r.p50, r.p90, r.p99, r.unit, r.n, r.extra
                    );
                }
                continue;
            }
            run.append(&note);
            eprintln!("({:.0} s)", started.elapsed().as_secs_f64());
            if system == System::Dredgr {
                crate::summary::print(run, &previous);
            }
        }
    }
    true
}

/// `cargo xtask ab <binary A> <binary B> [b|b3|b6|b7|b8|d1|h1|quiet|s]`: both dredgr builds started side by side, every
/// scenario alternating between them (`b`: G1 and the B rows only). Appends one section per
/// build and prints them side by side. Measuring both in one pass gives them the same machine
/// load, where two bench runs one after the other each meet their own.
pub fn ab(args: &[String]) -> bool {
    let (bins, part) = match args {
        [a, b] => ([a, b], Part::All),
        [a, b, m] if m == "b" => ([a, b], Part::B),
        [a, b, m] if m == "d1" => ([a, b], Part::D1),
        [a, b, m] if m == "quiet" => ([a, b], Part::Quiet),
        [a, b, m] if m == "b3" => ([a, b], Part::B3),
        [a, b, m] if m == "b6" => ([a, b], Part::B6),
        [a, b, m] if m == "b7" => ([a, b], Part::B7),
        [a, b, m] if m == "b8" => ([a, b], Part::B8),
        [a, b, m] if m == "b9" => ([a, b], Part::B9),
        [a, b, m] if m == "h1" => ([a, b], Part::H1),
        [a, b, m] if m == "s" => ([a, b], Part::S),
        _ => {
            eprintln!("usage: cargo xtask ab <dredgr binary A> <dredgr binary B> [b|b3|b6|b7|b8|b9|d1|h1|quiet|s]");
            return false;
        }
    };
    let b_only = part != Part::All;
    let bins: Vec<PathBuf> =
        bins.iter().map(|b| std::fs::canonicalize(b).unwrap_or_else(|e| panic!("{b}: {e}"))).collect();
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let started = Instant::now();
    let date = chrono_free_date();
    let builds = [Build { bin: bins[0].clone(), tag: "" }, Build { bin: bins[1].clone(), tag: "b" }];
    // B3 and B6 have starts of their own (30 Generic Torznab or native indexers); their rounds
    // alternate between the builds.
    let pair = [(System::Dredgr, Some(&builds[0])), (System::Dredgr, Some(&builds[1]))];
    let runs = if part == Part::B3 {
        passthrough_only(&pair, &date)
    } else if part == Part::B6 {
        native_only(&pair, &date)
    } else if part == Part::B7 {
        avistaz_only(&pair, &date)
    } else if part == Part::B8 {
        torrentday_only(&pair, &date)
    } else if part == Part::B9 {
        tamilmv_only(&pair, &date)
    } else if part == Part::H1 {
        grab_only(&pair, &date)
    } else if part == Part::S {
        steady_only(&pair, &date)
    } else {
        let cs: Vec<Ctx> = builds.iter().map(|b| Ctx::setup(System::Dredgr, BENCH, Some(b), &date)).collect();
        run_systems(cs, part)
    };
    let runs = if b_only {
        runs
    } else {
        with_own_starts(runs, &[(System::Dredgr, Some(&builds[0])), (System::Dredgr, Some(&builds[1]))])
    };
    let what = match part {
        Part::All => "the bench scenarios".to_string(),
        Part::B => "G1 and the B rows".to_string(),
        Part::Main => unreachable!("not an A/B part"),
        Part::B3 => {
            "B3, B3-first, B3-paged and B3-restart, on a start with 30 Generic Torznab indexers each (`ab A B b3`)"
                .to_string()
        }
        Part::B6 => "B6 alone, on a start with 30 native PassThePopcorn indexers each (`ab A B b6`)".to_string(),
        Part::B7 => "B7 alone, on a start with 30 native AvistaZ indexers each (`ab A B b7`)".to_string(),
        Part::B8 => "B8 alone, on a start with 30 native TorrentDay indexers each (`ab A B b8`)".to_string(),
        Part::B9 => "B9 alone, on a start with 30 native 1TamilMV indexers each (`ab A B b9`)".to_string(),
        Part::H1 => "H1 alone, on a start with 30 JSON indexers each (`ab A B h1`)".to_string(),
        Part::S => {
            let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
            format!(
                "B2 in windows of 500 searches on starts with 30 HTML indexers each, build {} aged first by {} unmeasured HTML searches (`ab A B s`, S_AGED, S_AGE)",
                if env("S_AGED", 0) == 0 { "A" } else { "B" },
                env("S_AGE", 3000)
            )
        }
        Part::D1 => format!("G1 and D1 alone, {} bursts each (`ab A B d1`, AB_BURSTS)", d1_bursts()),
        Part::Quiet => {
            format!("G1 and the searches after a quiet spell, {} rounds (`ab A B quiet`, AB_ROUNDS)", quiet_rounds())
        }
    };
    for (run, (b, other)) in runs.iter().zip([(&bins[0], &bins[1]), (&bins[1], &bins[0])]) {
        let note = format!(
            "`cargo xtask ab`: {what} against two dredgr builds at once, alternating between them; this section is `{}`, \
             measured alongside `{}`. {}",
            b.display(),
            other.display(),
            bench_note().trim_start_matches("`cargo xtask bench`: the bench scenarios ")
        );
        let note = if part == Part::B3 {
            format!("{note} B3: 30 Generic Torznab indexers of the mock's Torznab site per build.")
        } else if part == Part::B6 {
            format!(
                "{note} B6: 30 native PassThePopcorn indexers of the mock's PTP-style site (`style` `ptp`: 100 torrents in 40 films) per build, each at a host of its own; rounds every 4.5 s (the tracker's own limit is 4 s)."
            )
        } else if part == Part::B7 {
            format!("{note} {B7_NOTE}")
        } else if part == Part::B8 {
            format!("{note} {B8_NOTE}")
        } else if part == Part::B9 {
            format!("{note} {B9_NOTE}")
        } else {
            note
        };
        // BENCH_NO_LOG=1 as for `bench` (a run beside a sampler or a preload).
        if std::env::var("BENCH_NO_LOG").is_ok_and(|v| v == "1") {
            for r in &run.rows {
                eprintln!("{} {} {}", if run.tag.is_empty() { "A" } else { "B" }, r.id, r.extra);
            }
            continue;
        }
        run.append(&note);
    }
    if std::env::var("BENCH_NO_LOG").is_ok_and(|v| v == "1") {
        eprintln!("BENCH_NO_LOG=1: {} rows not appended", runs.iter().map(|r| r.rows.len()).sum::<usize>());
    } else {
        eprintln!(
            "{} rows appended ({:.0} s)",
            runs.iter().map(|r| r.rows.len()).sum::<usize>(),
            started.elapsed().as_secs_f64()
        );
    }
    crate::summary::print_ab(&runs[0], &runs[1], &bins[0], &bins[1]);
    true
}

fn write_dredgr_config(all: &[(&str, usize)], profile: Profile, tag: &str, old: bool) -> PathBuf {
    let dir =
        rig::run_dir().join(if tag.is_empty() { "dredgr-bench".to_string() } else { format!("dredgr-bench-{tag}") });
    std::fs::create_dir_all(&dir).expect("dredgr dir");
    // Only a profile with that many spares has the case (else the index would name another indexer).
    let blackhole = (profile.spare > BLACKHOLE_SPARE).then_some(profile.json + profile.html + BLACKHOLE_SPARE);
    let port = if tag.is_empty() { rig::DREDGR_PORT } else { rig::DREDGR_PORT + 1 };
    // Definitions of their own (A2) are written next to the configuration, as Prowlarr's are
    // into its folder; the shared ones are read from `rig/defs`. The login sites share theirs in
    // dredgr either way (its sessions are per indexer).
    let defs = dir.join("defs");
    let own = |kind: &str| kind != "login" && own_definition(profile, kind);
    if ["json", "html"].iter().any(|k| own(k)) {
        let _ = std::fs::remove_dir_all(&defs);
        std::fs::create_dir_all(&defs).expect("dredgr definitions dir");
        for (file, text) in definition_files(profile) {
            std::fs::write(defs.join(&file), text).expect("write definition");
        }
    }
    let indexers: Vec<Value> = all
        .iter()
        .enumerate()
        .map(|(n, &(kind, i))| {
            let url = site_url(kind, i, tag, profile.tls);
            // The connect case of the failure matrix: the mock's port that never accepts.
            let url = if Some(n) == blackhole { url.replace(&format!(":{}/", rig::MOCK_PORT), &format!(":{}/", rig::MOCK_PORT + 1)) } else { url };
            let mut ix = json!({
                "id": n + 1,
                "name": site_name(kind, i, tag),
                "definition": if own(kind) { defs.join(format!("dredgrbench{kind}{i}.yml")) } else { rig::root().join(format!("rig/defs/dredgrbench{kind}.yml")) },
                "base_url": url,
            });
            if kind == "login" {
                ix["settings"] = json!(LOGIN_SETTINGS);
            }
            if kind == "torznab" {
                let o = ix.as_object_mut().expect("indexer object");
                o.remove("definition");
                o.insert("torznab".into(), json!({}));
            }
            if kind == "ptp" {
                let o = ix.as_object_mut().expect("indexer object");
                o.remove("definition");
                o.insert("native".into(), json!("ptp"));
                o.insert("settings".into(), json!(PTP_SETTINGS.iter().map(|(n, _, v)| [n, v]).collect::<Vec<_>>()));
            }
            if kind == "avistaz" {
                let o = ix.as_object_mut().expect("indexer object");
                o.remove("definition");
                o.insert("native".into(), json!("avistaz"));
                o.insert("settings".into(), json!(AVISTAZ_SETTINGS));
            }
            if kind == "torrentday" {
                let o = ix.as_object_mut().expect("indexer object");
                o.remove("definition");
                o.insert("native".into(), json!("torrentday"));
                o.insert("settings".into(), json!([["cookie", TORRENTDAY_COOKIE]]));
            }
            if kind == "tamilmv" {
                let o = ix.as_object_mut().expect("indexer object");
                o.remove("definition");
                o.insert("native".into(), json!("tamilmv"));
            }
            ix
        })
        .collect();
    // Every bench start begins with an empty store, so no row depends on an earlier run's (a
    // login site's saved session would make C2's first search need no login); the
    // restarts within a run reuse it.
    let data = dir.join("data");
    if data.exists() {
        std::fs::remove_dir_all(&data).unwrap_or_else(|e| panic!("remove {}: {e}", data.display()));
    }
    let mut config = json!({
        "listen": format!("127.0.0.1:{port}"),
        "api_key": "benchkey0123456789abcdef",
        "deadline_s": DREDGR_BENCH_DEADLINE_S,
        "data_dir": data,
        // No download of the upstream definitions in the rig.
        "definitions_url": "",
        "indexers": indexers,
    });
    if profile.default_deadline {
        config.as_object_mut().expect("config object").remove("deadline_s");
    }
    if old {
        config.as_object_mut().expect("config object").remove("definitions_url");
    }
    if let Some(Value::Object(service)) = DREDGR_SERVICE.lock().expect("service settings lock").clone() {
        config.as_object_mut().expect("config object").extend(service);
    }
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write dredgr config");
    path
}

/// dredgr's data directory in a bench start, from its own files as `Ctx::setup` lists them (the
/// binary, then the directory of its configuration file).
fn dredgr_data_dir(own: &[PathBuf]) -> PathBuf {
    let dir = &own[1];
    assert!(dir.join("dredgr.json").is_file(), "{} holds no dredgr configuration", dir.display());
    dir.join("data")
}

/// The 25 JSON and 25 HTML indexers of the mixed fan-out rows.
fn mixed(c: &Ctx) -> Vec<Indexer> {
    c.json.iter().take(25).chain(c.html.iter().take(25)).cloned().collect()
}

fn all_json(c: &Ctx) -> Vec<Indexer> {
    c.json.clone()
}

/// The training load of profile-guided optimisation: the bench's searches and bursts
/// against the build `rig::dredgr_bin` names (an instrumented build through
/// `DREDGR_BIN`), measured as usual but recorded nowhere. Failure paths are left out on purpose:
/// what training never runs is laid out as cold code.
pub fn train() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let build = Build { bin: rig::dredgr_bin(), tag: "" };
    let mut cs = vec![Ctx::setup(System::Dredgr, BENCH, Some(&build), &chrono_free_date())];
    cs[0].run.load = None;
    caps(&mut cs[0]);
    overhead(&mut cs, "B1", "training: JSON searches", "json", 300);
    overhead(&mut cs, "B2", "training: HTML searches", "html", 300);
    fan_out(&mut cs, "D1", "training: bursts", mixed, flat_200, None, 0, 6);
    for r in &cs[0].run.rows {
        eprintln!("training {}: p50 {:.2} {}", r.id, r.p50, r.unit);
    }
    // Dropping the context stops dredgr with SIGTERM; it exits through `exit`, which writes the
    // profile.
    drop(cs);
    // The other kinds of indexer the apps search through: Generic Torznab (B3's site)
    // and a native tracker (B6's PassThePopcorn), each on a start of its own, whose counts are
    // merged with the first's; without them their code is laid out as cold.
    for (profile, id, kind) in [(B3, "B3", "torznab"), (B6, "B6", "ptp")] {
        let mut cs = vec![Ctx::setup(System::Dredgr, profile, Some(&build), &chrono_free_date())];
        cs[0].run.load = None;
        overhead(&mut cs, id, &format!("training: {kind} searches"), kind, 300);
        for r in &cs[0].run.rows {
            eprintln!("training {}: p50 {:.2} {}", r.id, r.p50, r.unit);
        }
    }
}

/// A native tracker's bench searches as a training part of their own (`kind` `avistaz`, B7's,
/// or `torrentday`, B8's), on a start of its own; not in [`train`], whose set is `all`
/// (`train::parts`).
pub fn train_native(kind: &str) {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let build = Build { bin: rig::dredgr_bin(), tag: "" };
    let (profile, id) = match kind {
        "avistaz" => (B7, "B7"),
        "torrentday" => (B8, "B8"),
        other => panic!("no native training part {other:?}"),
    };
    let mut cs = vec![Ctx::setup(System::Dredgr, profile, Some(&build), &chrono_free_date())];
    cs[0].run.load = None;
    if kind == "avistaz" {
        log_in_first(&mut cs);
    }
    overhead(&mut cs, id, &format!("training: {kind} searches"), kind, 300);
    for r in &cs[0].run.rows {
        eprintln!("training {}: p50 {:.2} {}", r.id, r.p50, r.unit);
    }
}

/// The start-up trace of `cargo xtask pgo` (`pgo train startup`): dredgr started with the
/// bench's indexers and left idle until its memory settles, as for G1, then stopped. The
/// functions it ran are laid out together in the profile-guided build (`pgo.rs`).
pub fn train_startup() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let build = Build { bin: rig::dredgr_bin(), tag: "" };
    let cs = vec![Ctx::setup(System::Dredgr, BENCH, Some(&build), &chrono_free_date())];
    let settled = settle_rss(&cs);
    eprintln!("training startup: settled at {:.2} MB after {} s", settled[0].0 as f64 / 1024.0, settled[0].1);
    // Dropping the context stops dredgr with SIGTERM; it exits through `exit`, which writes the
    // profile.
    drop(cs);
}

/// Wall time per scenario, printed as the run goes, to see where a bench's minutes go.
struct Lap(Instant);

impl Lap {
    fn done(&mut self, what: &str) {
        eprintln!("  ({what}: {:.1} s)", self.0.elapsed().as_secs_f64());
        self.0 = Instant::now();
    }
}

/// Resident memory (kB) of each system once it has settled (two readings 1 s apart within 1%), at
/// most 30 s after setup, and the seconds that took: dredgr settles in a second or two, Prowlarr
/// takes longer. With them, the resident memory by kind then (`rig::rss_parts_kb`) for the row's
/// extras.
fn settle_rss(cs: &[Ctx]) -> Vec<(u64, u64, Value)> {
    eprintln!("waiting for resident memory to settle (at most 30 s)...");
    let settle_start = Instant::now();
    let pids: Vec<u32> = cs.iter().map(|c| c.sut.proc.pid()).collect();
    let mut last: Vec<u64> = pids.iter().map(|&p| rig::memory_kb(p).0).collect();
    let mut settled: Vec<Option<(u64, u64, Value)>> = vec![None; cs.len()];
    while settled.iter().any(Option::is_none) {
        std::thread::sleep(Duration::from_secs(1));
        let elapsed = settle_start.elapsed();
        for ((s, l), &pid) in settled.iter_mut().zip(&mut last).zip(&pids) {
            let now = rig::memory_kb(pid).0;
            if s.is_none()
                && (elapsed >= Duration::from_secs(30)
                    || (elapsed >= Duration::from_secs(2) && now.abs_diff(*l) * 100 <= *l))
            {
                *s = Some((now, elapsed.as_secs(), rig::rss_parts_kb(pid)));
            }
            *l = now;
        }
    }
    settled.into_iter().map(|s| s.expect("settled")).collect()
}

/// D6's indexers: 100 JSON and 100 HTML ones, on their own start of the system.
const D6: Profile = Profile {
    json: 100,
    html: 100,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// D6's latency mix: F3's, 60 ms to 1.5 s with 10% jitter, spread over the 200
/// indexers so that every latency has 10 JSON and 10 HTML sites.
fn d6_latency(i: usize) -> (u64, u64) {
    let ms = crate::arr_bench::LATENCY_MS[i % crate::arr_bench::LATENCY_MS.len()];
    (ms, ms / 10)
}

fn all_indexers(c: &Ctx) -> Vec<Indexer> {
    c.json.iter().chain(&c.html).cloned().collect()
}

/// D6: each system started again with 200 indexers, its idle memory once
/// settled (`G1-200`), one warm-up burst (the first contact with every site; in the row's extras)
/// and six measured bursts to all 200 at the mixed latencies, then its peak memory over that
/// start (`G2-200`). One run per system, which the caller appends or merges into the system's
/// main run.
fn many_indexers(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, D6, b, date)).collect();
    let n = D6.json + D6.html;
    let settled = settle_rss(&cs);
    for (c, (rss, after, parts)) in cs.iter_mut().zip(settled) {
        c.run.value(
            "G",
            "G1-200",
            &format!("resident memory, idle after setup once settled (at most 30 s), {n} indexers"),
            "MB",
            rss as f64 / 1024.0,
            json!({"settled_after_s": after, "parts_kb": parts}),
        );
    }
    let label =
        format!("fan-out overhead, {n} healthy indexers ({} JSON, {} HTML) at 60 ms to 1.5 s", D6.json, D6.html);
    fan_out(&mut cs, "D6", &label, all_indexers, d6_latency, None, 1, 6);
    for c in cs.iter_mut() {
        let (rss, peak) = rig::memory_kb(c.sut.proc.pid());
        c.run.value(
            "G",
            "G2-200",
            &format!("peak resident memory from start through D6, {n} indexers"),
            "MB",
            peak as f64 / 1024.0,
            json!({"resident_at_end_mb": (rss as f64 / 1024.0).round()}),
        );
    }
    eprintln!("  (D6 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// A2's indexers: 250 JSON and 250 HTML ones, each of a definition of its own, as a user's 500
/// indexers would be (every site numbered 1 to 250 per kind keeps a loopback address of its own).
const A2: Profile = Profile {
    json: 250,
    html: 250,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: true,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// A2: each system set up with 500 indexers, its idle memory once settled
/// (`G1-500`), then started again ten times: process start to `/ping` (`A0-500`) and to the
/// first successful `t=caps` of the last indexer created (`A2`), and in A2's extras the time
/// until all 500 have answered `t=caps`, asked one after the other. No search is sent, so no
/// indexer is in back-off when caps is asked. These starts reuse the store the setup start wrote
/// (nothing written); dredgr is then started ten times more on an empty data directory
/// (`A0-500-fresh`, `A2-fresh`: the store created and all 500 rows written).
fn many_at_start(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, A2, b, date)).collect();
    let n = A2.json + A2.html;
    let settled = settle_rss(&cs);
    let ids: Vec<u64> = cs[0].json.iter().chain(&cs[0].html).map(|ix| ix.id).collect();
    for c in &cs {
        let mine: Vec<u64> = c.json.iter().chain(&c.html).map(|ix| ix.id).collect();
        assert_eq!(mine, ids, "the systems numbered their indexers differently");
    }
    let (mut runs, mut starts, mut logs, mut owns) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (c, (rss, after, parts)) in cs.into_iter().zip(settled) {
        let Ctx { sut, mut run, restart, log_name, own, listen, .. } = c;
        owns.push((own, listen));
        run.value(
            "G",
            "G1-500",
            &format!("resident memory, idle after setup once settled (at most 30 s), {n} indexers"),
            "MB",
            rss as f64 / 1024.0,
            json!({"settled_after_s": after, "parts_kb": parts}),
        );
        drop(sut);
        runs.push(run);
        starts.push(restart);
        logs.push(log_name);
    }
    std::thread::sleep(Duration::from_secs(1));
    let last = *ids.last().expect("indexers");
    let mut restarts = restarts_of(&mut runs, &starts, &logs, &owns);
    startup(
        &mut restarts,
        n,
        &format!("/{last}/api?t=caps"),
        10,
        StartRows { ping: "A0-500", caps: "A2", all_ids: &ids, fresh_store: false },
    );
    // The same starts on an empty data directory each time: the store created and all 500 rows
    // written before the socket answers. dredgr only: Prowlarr's indexers are added
    // through its API after its first start, so it has no such start.
    let mut fresh: Vec<Restart> = restarts.into_iter().filter(|s| s.run.system == "dredgr").collect();
    if !fresh.is_empty() {
        startup(
            &mut fresh,
            n,
            &format!("/{last}/api?t=caps"),
            10,
            StartRows { ping: "A0-500-fresh", caps: "A2-fresh", all_ids: &ids, fresh_store: true },
        );
    }
    drop(fresh);
    eprintln!("  (A2 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    runs
}

/// `cargo xtask bench a3` (`a3-prowlarr`): the startup rows alone on the bench's indexers, warm
/// (A0, A1) and then cold (A3), so the two are measured in one run.
fn cold_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, BENCH, b, date)).collect();
    let configured = BENCH.json + BENCH.html + BENCH.spare;
    // The last JSON indexer, as in `run_systems`.
    let caps_path = format!("/{}/api?t=caps", cs[0].json[BENCH.json - 1].id);
    let (mut runs, mut starts, mut logs, mut owns) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for c in cs {
        let Ctx { sut, run, restart, log_name, own, listen, .. } = c;
        drop(sut);
        runs.push(run);
        starts.push(restart);
        logs.push(log_name);
        owns.push((own, listen));
    }
    std::thread::sleep(Duration::from_secs(1));
    let mut restarts = restarts_of(&mut runs, &starts, &logs, &owns);
    startup(&mut restarts, configured, &caps_path, 10, A1_ROWS);
    cold_startup(&mut restarts, configured, &caps_path, 10);
    drop(restarts);
    eprintln!("  (A3 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    runs
}

/// `cargo xtask bench h1` (`h1-prowlarr`): H1 alone, on a start with the bench's 30 JSON
/// indexers only (H1 grabs from those), for a quick look or Prowlarr's baseline column.
fn grab_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    const H1_ALONE: Profile = Profile {
        json: 30,
        html: 0,
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: false,
        dl: 0,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, H1_ALONE, b, date)).collect();
    grabs(&mut cs, H1_ROUNDS);
    eprintln!("  (H1 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// The mock configuration of a download-block site (`dredgrbenchdl`, row H1-dl): the bench JSON
/// pages with their details pages (the mock's) and 50 kB torrents, and the `before` request's
/// page.
pub(crate) fn dl_site() -> Value {
    json!({
        "total": 100,
        "torrent_bytes": H1_TORRENT_BYTES,
        "routes": [{"method": "POST", "path": "thanks.php", "body": "<html><body><p>Thanks for saying thanks!</p></body></html>"}],
    })
}

/// H1-dl's rounds: each round one grab per download-block indexer.
const H1_DL_ROUNDS: usize = 10;

/// Between the starts of two grabs of an H1-dl round: a grab's requests are 2 s apart (the host
/// spacing), so grabs started back to back would meet each other's requests; 70 ms apart, the 30
/// of a round fill one spacing and each request finds the system idle.
const H1_DL_STAGGER: Duration = Duration::from_millis(70);

/// The host spacing both systems keep between requests to one site (dredgr's default, never
/// closer than Prowlarr's; Prowlarr's measured): what H1-dl takes off a grab's waits between its
/// requests.
const H1_DL_SPACING_MS: f64 = 2000.0;

/// `cargo xtask bench h1dl` (`h1dl-prowlarr`): H1-dl alone, on a start with 30 indexers of
/// `dredgrbenchdl` (the bench JSON site, links through a `download` block).
fn grab_dl_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    const H1_DL: Profile = Profile {
        json: 0,
        html: 0,
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: false,
        dl: 30,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    let started = Instant::now();
    let mut runs = Vec::new();
    for &(s, b) in systems {
        let mut c = Ctx::setup(s, H1_DL, b, date);
        grabs_dl(&mut c, H1_DL_ROUNDS);
        runs.push(c.run);
    }
    eprintln!("  (H1-dl with its start: {:.1} s)", started.elapsed().as_secs_f64());
    runs
}

/// What the site saw of one grab: its requests in order of arrival.
fn grab_requests<'a>(log: &'a [Value], site: &str, id: u64) -> Vec<&'a Value> {
    let ours = |e: &&Value| {
        if e["site"] != site {
            return false;
        }
        let uri = e["uri"].as_str().unwrap_or("");
        let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
        let has_id = |text: &str| {
            text.split('&').any(|kv| {
                kv.split_once('=').is_some_and(|(k, v)| (k == "id" || k == "torrentid") && v == id.to_string())
            })
        };
        path.ends_with(&format!("/download/{id}.torrent"))
            || (path.ends_with("/details.php") && has_id(query))
            || (path.ends_with("/thanks.php") && has_id(e["body"].as_str().unwrap_or("")))
    };
    let mut found: Vec<&Value> = log.iter().filter(ours).collect();
    found.sort_by_key(|e| e["recv_us"].as_u64().expect("recv_us"));
    found
}

/// H1-dl: a grab through a definition's `download` block: the link from the system's own
/// feed; the system POSTs `before` (`thanks.php`), reads the release's details page (~25 kB, the
/// mock's), picks the file's link with the block's selector and hands the 50 kB torrent to the
/// client. Mock latency 0. Each grab's requests keep the host spacing (2 s) in both systems, so a
/// grab takes about 4 s whatever the system does; two rows: H1-dl, the overhead beyond the site's
/// time and the spacing (the client's wait until the first request, after the last answer, and
/// between two requests whatever exceeds the spacing, or, for two requests sent less than 90% of
/// the spacing apart, the time from one's answer to the next), as H1's overhead; H1-dl-total, the
/// grab as the app waits for it. 10 rounds of one grab per indexer, started 70 ms apart; every
/// torrent must arrive whole, and the site must see `before`, then the page, then the file.
fn grabs_dl(c: &mut Ctx, rounds: usize) {
    let mut links: Vec<Vec<(u64, String)>> = Vec::new();
    for ix in c.dl.clone() {
        c.wait_turn(&ix);
        let reply = c.search(&ix, &token("h"), 30).expect("search for links");
        assert_eq!(reply.status, 200, "H1-dl links: status {} body {:.200}", reply.status, reply.body);
        let found = grab_links(&reply.body);
        assert_eq!(found.len(), 100, "H1-dl links: expected 100 items from {}", ix.site);
        links.push(found);
    }
    let mark = log_mark();
    let cpu_before = rig::cpu_us(c.sut.proc.pid());
    // (site, release id, reply)
    let mut replies: Vec<(String, u64, Reply)> = Vec::with_capacity(rounds * c.dl.len());
    for round in 0..rounds {
        let start =
            c.dl.iter().map(|ix| c.free_at(ix)).max().expect("download-block indexers") + Duration::from_millis(100);
        let got: Vec<(Reply, Vec<u8>)> = std::thread::scope(|s| {
            let handles: Vec<_> = links
                .iter()
                .enumerate()
                .map(|(i, of_ix)| {
                    let link = of_ix[round].1.clone();
                    let at = start + H1_DL_STAGGER * i as u32;
                    s.spawn(move || {
                        sleep_until(at);
                        http::get_bytes(&link, 60).unwrap_or_else(|e| panic!("H1-dl grab {link}: {e}"))
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("grab thread")).collect()
        });
        let now = Instant::now();
        for ((ix, of_ix), (reply, body)) in c.dl.iter().zip(&links).zip(got) {
            assert_eq!(
                reply.status,
                200,
                "H1-dl grab from {}: status {} {:.300}",
                ix.site,
                reply.status,
                String::from_utf8_lossy(&body)
            );
            assert_eq!(body.len(), H1_TORRENT_BYTES, "H1-dl grab from {}: the torrent's size", ix.site);
            assert!(
                body.starts_with(b"d8:announce") && body.ends_with(b"ee"),
                "H1-dl grab from {}: not the torrent",
                ix.site
            );
            replies.push((ix.site.clone(), of_ix[round].0, reply));
        }
        for ix in &c.dl {
            c.last_hit.insert(ix.id, now);
        }
    }
    let cpu_ms = (rig::cpu_us(c.sut.proc.pid()) - cpu_before) as f64 / 1000.0;
    let log = mock_log_since(mark);
    let mut overheads = Vec::new();
    let mut totals = Vec::new();
    let (mut befores, mut afters, mut sites) = (Vec::new(), Vec::new(), Vec::new());
    let mut apart: Vec<Vec<f64>> = Vec::new();
    let mut per_grab: BTreeMap<usize, usize> = BTreeMap::new();
    let mut sequence: Vec<String> = Vec::new();
    let mut slowest = (f64::MIN, Value::Null);
    for (site, id, reply) in &replies {
        let reqs = grab_requests(&log, site, *id);
        let shape: Vec<String> = reqs
            .iter()
            .map(|e| {
                let uri = e["uri"].as_str().unwrap_or("");
                let path = uri.split('?').next().unwrap_or(uri).rsplit('/').next().unwrap_or("");
                format!(
                    "{} {}",
                    e["method"].as_str().unwrap_or(""),
                    if path.ends_with(".torrent") { "download/<id>.torrent" } else { path }
                )
            })
            .collect();
        assert!(shape.len() >= 3, "H1-dl: {site} release {id}: the site saw {shape:?}");
        assert_eq!(
            &shape[..2],
            &["POST thanks.php".to_string(), "GET details.php".to_string()],
            "H1-dl: {site} release {id}: before, then the page"
        );
        assert!(
            shape[2..].iter().all(|s| s == "GET download/<id>.torrent"),
            "H1-dl: {site} release {id}: then the file: {shape:?}"
        );
        assert!(reqs.iter().all(|e| e["status"] == 200), "H1-dl: {site} release {id}: a request not answered 200");
        if sequence.is_empty() {
            sequence = shape.clone();
        }
        *per_grab.entry(reqs.len()).or_default() += 1;
        let us = |e: &Value, k: &str| e[k].as_u64().expect("log times") as f64;
        let before = (us(reqs[0], "recv_us") - reply.sent_us as f64) / 1000.0;
        let after = (reply.done_us as f64 - us(reqs[reqs.len() - 1], "resp_us")) / 1000.0;
        let site_ms: f64 = reqs.iter().map(|e| us(e, "resp_us") - us(e, "recv_us")).sum::<f64>() / 1000.0;
        let mut excess = 0.0;
        let mut gaps = Vec::new();
        for (k, w) in reqs.windows(2).enumerate() {
            let gap = (us(w[1], "recv_us") - us(w[0], "recv_us")) / 1000.0;
            // Spaced: what it waited beyond the spacing. Prowlarr's requests arrive up to ~1 ms
            // short of 2 s apart (its own clock starts the spacing before the request leaves),
            // so a gap within a tenth of the spacing counts as spaced.
            excess += if gap >= H1_DL_SPACING_MS * 0.9 {
                (gap - H1_DL_SPACING_MS).max(0.0)
            } else {
                (us(w[1], "recv_us") - us(w[0], "resp_us")) / 1000.0
            };
            if apart.len() <= k {
                apart.push(Vec::new());
            }
            apart[k].push(gap);
            gaps.push((gap * 100.0).round() / 100.0);
        }
        if before + after + excess > slowest.0 {
            let round = |v: f64| (v * 100.0).round() / 100.0;
            slowest = (
                before + after + excess,
                json!({"site": site, "release": id, "before_first": round(before), "starts_apart_ms": gaps, "after_last": round(after), "site_ms": round(site_ms), "conns": reqs.iter().map(|e| (e["conn"].clone(), e["conn_req"].clone())).collect::<Vec<_>>()}),
            );
        }
        overheads.push(before + after + excess);
        totals.push(reply.total_ms());
        befores.push(before);
        afters.push(after);
        sites.push(site_ms);
    }
    let p50 = |v: &[f64]| (percentile(v, 50.0) * 100.0).round() / 100.0;
    let extra = json!({
        "requests_per_grab": per_grab.iter().map(|(n, k)| (n.to_string(), json!(k))).collect::<serde_json::Map<String, Value>>(),
        "requests": sequence,
        "starts_apart_ms_p50": apart.iter().map(|v| p50(v)).collect::<Vec<f64>>(),
        "before_first_p50": p50(&befores),
        "after_last_p50": p50(&afters),
        "site_ms_p50": p50(&sites),
        "total_ms_p50": p50(&totals),
        "response_bytes": H1_TORRENT_BYTES,
        "cpu_ms_per_grab": (cpu_ms / replies.len() as f64 * 100.0).round() / 100.0,
        "slowest": slowest.1,
    });
    c.run.dist(
        "H",
        "H1-dl",
        "grab through a download block (before POST, ~25 kB details page, a selector, 50 kB torrent), mock latency 0: overhead beyond the site's time and the 2 s host spacing",
        "ms",
        &overheads,
        extra,
    );
    c.run.dist(
        "H",
        "H1-dl-total",
        "the same grabs: the client's wait, host spacing included",
        "ms",
        &totals,
        json!({"spacing_ms": H1_DL_SPACING_MS}),
    );
}

/// The releases in the apps' category (TV) F2's sites give for every search: more than the apps'
/// page of 100. Every third release of a bench site is a movie, so the site gives 225 rows.
const F2_ROWS: usize = 150;
const F2_SITE_ROWS: usize = F2_ROWS / 2 * 3;

/// F2's rounds: each round asks every case's first page, then its second.
const F2_ROUNDS: usize = 5;

/// The apps' page size and the gap they leave between two requests to one indexer (Sonarr
/// 4.0.20 and Radarr 6.4.4, `NewznabRequestGenerator` and `HttpIndexerBase`: `PageSize = 100`,
/// `RateLimit` 2 s per indexer, pages fetched one after the other).
const APP_PAGE: usize = 100;
const APP_SPACING: Duration = Duration::from_secs(2);

/// F2, paging as the apps page: a site gives 150 TV releases (and 75 movies)
/// for every search, which the apps ask with `cat=5000`; the
/// client asks the first page as Sonarr does (`offset=0&limit=100`) and, since that page held at
/// least 100 items, the next one (`offset=100&limit=100`) 2 s after the first was sent (the
/// apps' spacing per indexer). Three cases on indexers of their own: a JSON and an HTML search,
/// and an RSS request (no terms; Sonarr asks its second page when the first does not reach the
/// last release it saw). The row's value is upstream requests per paged search (both pages;
/// target 1, Prowlarr's); the extras hold what each page carried (items, distinct guids, status)
/// and how long each took.
fn paging(cs: &mut [Ctx]) {
    fn search(t: &str) -> String {
        format!("t=tvsearch&cat=5000&extended=1&q={t}")
    }
    fn rss(_: &str) -> String {
        "t=tvsearch&cat=5000&extended=1".to_string()
    }
    let cases: Vec<Vec<PagedCase>> = cs
        .iter()
        .map(|c| {
            let (j, h) = (&c.json, &c.html);
            vec![
                PagedCase::new("json_search", &j[j.len() - 3], search),
                PagedCase::new("html_search", &h[h.len() - 1], search),
                PagedCase::new("json_rss", &j[j.len() - 2], rss),
            ]
        })
        .collect();
    let label = format!(
        "paged search as the apps page it: {F2_ROWS} rows in the asked category at the site, offset=0 then offset={APP_PAGE} (limit={APP_PAGE}) 2 s later: upstream requests per paged search"
    );
    paged_searches(cs, cases, F2_SITE_ROWS, F2_ROUNDS, "F", "F2", &label);
}

/// One case of a paged-search row: an indexer of its own and the query of both pages (without
/// `offset` and `limit`), made from a unique token; what each page answered and how many upstream
/// requests each paged search sent.
struct PagedCase {
    name: &'static str,
    ix: Indexer,
    query: fn(&str) -> String,
    pages: [Vec<Reply>; 2],
    upstream: Vec<usize>,
}

impl PagedCase {
    fn new(name: &'static str, ix: &Indexer, query: fn(&str) -> String) -> PagedCase {
        PagedCase { name, ix: ix.clone(), query, pages: [vec![], vec![]], upstream: vec![] }
    }
}

/// Paging as the apps page: each case's site gives `site_rows` rows; every round asks
/// each case's first page (`offset=0&limit=100`) and, 2 s after it was sent, the second
/// (`offset=100`). The row's value is upstream requests per paged search (both pages); the extras
/// hold what each page carried (items, distinct guids, status) and how long each took. The sites
/// serve the bench's usual 100 rows again afterwards.
fn paged_searches(
    cs: &mut [Ctx],
    mut cases: Vec<Vec<PagedCase>>,
    site_rows: usize,
    rounds: usize,
    area: &str,
    id: &str,
    label: &str,
) {
    for (c, cases) in cs.iter_mut().zip(&cases) {
        for case in cases {
            configure(&case.ix, json!({"total": site_rows}));
            c.wait_turn(&case.ix);
        }
    }
    for _ in 0..rounds {
        for (c, cases) in cs.iter_mut().zip(&mut cases) {
            for case in cases.iter_mut() {
                c.wait_turn(&case.ix);
                let mark = log_mark();
                let q = (case.query)(&token("p"));
                let sent = Instant::now();
                for (page, offset) in [0, APP_PAGE].into_iter().enumerate() {
                    if page == 1 {
                        sleep_until(sent + APP_SPACING);
                    }
                    let r = http::get(&c.feed_url(&case.ix, &format!("{q}&offset={offset}&limit={APP_PAGE}")), 60)
                        .expect("paged search");
                    case.pages[page].push(r);
                }
                c.last_hit.insert(case.ix.id, Instant::now());
                case.upstream.push(mock_log_since(mark).iter().filter(|l| l["site"] == case.ix.site.as_str()).count());
            }
        }
    }
    for (c, cases) in cs.iter_mut().zip(cases) {
        let mut extra = serde_json::Map::new();
        let (mut upstream, mut pairs) = (0, 0);
        for case in &cases {
            configure(&case.ix, json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES}));
            let page = |replies: &[Reply]| -> Value {
                let mut ms: Vec<f64> = replies.iter().map(Reply::total_ms).collect();
                ms.sort_by(f64::total_cmp);
                let r2 = |x: f64| (x * 100.0).round() / 100.0;
                json!({
                    "statuses": replies.iter().map(|r| r.status).collect::<Vec<_>>(),
                    "items": replies.iter().map(|r| items(&r.body)).collect::<Vec<_>>(),
                    "distinct_guids": replies.iter().map(|r| guids(&r.body).len()).collect::<Vec<_>>(),
                    "ms_p50": r2(percentile(&ms, 50.0)),
                    "ms_max": r2(*ms.last().expect("a page")),
                })
            };
            // Releases the two pages of one paged search have in common: 0 when the site pages.
            let repeated: Vec<usize> = case.pages[0]
                .iter()
                .zip(&case.pages[1])
                .map(|(a, b)| guids(&a.body).intersection(&guids(&b.body)).count())
                .collect();
            upstream += case.upstream.iter().sum::<usize>();
            pairs += case.upstream.len();
            extra.insert(
                case.name.to_string(),
                json!({"first_page": page(&case.pages[0]), "second_page": page(&case.pages[1]), "guids_on_both_pages": repeated, "upstream_per_paged_search": case.upstream}),
            );
        }
        c.run.value(area, id, label, "requests", upstream as f64 / pairs as f64, Value::Object(extra));
    }
}

/// The distinct guids of a feed.
fn guids(body: &str) -> std::collections::HashSet<&str> {
    body.split("<guid")
        .skip(1)
        .filter_map(|g| g.split_once('>').and_then(|(_, rest)| rest.split("</guid>").next()))
        .collect()
}

/// F2 alone (`cargo xtask bench f2`): two JSON and one HTML indexer.
fn paging_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    const F2_ALONE: Profile = Profile {
        json: 3,
        html: 1,
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: false,
        dl: 0,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, F2_ALONE, b, date)).collect();
    paging(&mut cs);
    eprintln!("  (F2 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// B3's indexers: 30 Generic Torznab indexers of the mock's Torznab site, a round of 30 like B1's.
const B3: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 30,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// The items B3's paged case's sites hold: more than the apps' page of 100, so the second page
/// must come from the site.
const B3_PAGED_ROWS: usize = 150;

/// B3, Torznab passthrough, alone (`cargo xtask bench b3`): Generic Torznab
/// indexers of the mock's Torznab site (100 items a search, every field the feed has).
/// 1. B3-first: the first search of each indexer, one after the other: both systems fetch the
///    site's caps first (dredgr at its first search; Prowlarr again after its start
///    although it fetched them when the indexer was added), so this is the time to a first answer
///    after a start.
/// 2. B3: local overhead per search as B1 measures it (`overhead`, rounds of 30 every host
///    spacing, `t=search&q=<token>`).
/// 3. B3-paged: paging as the apps page (`paged_searches`) on three of them, whose sites now hold
///    150 items: a search and an RSS request (no terms). The site pages itself, so the second page
///    is a request of its own: 2 upstream requests per paged search, 100 then 50
///    items, none on both. Without `cat`: the mock's Torznab site ignores it, so the apps'
///    `cat=5000` would only make both systems drop its movies (the category rule, which the
///    recorded replay covers: `tzfull-cat-parent`), not test paging.
/// 4. B3-restart: the system restarted, then B3-first's search on ten indexers.
fn passthrough_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, B3, b, date)).collect();
    for c in cs.iter_mut() {
        let ixs = c.torznab.clone();
        let firsts = first_searches(c, &ixs);
        c.run.dist("B", "B3-first", "first search of each Generic Torznab indexer after the start, 100 items (Prowlarr fetched the caps when the indexer was added)", "ms", &firsts.0, firsts.1);
    }
    let bytes = {
        let ix = cs[0].torznab[0].clone();
        cs[0].wait_turn(&ix);
        http::get(&rig::mock_url(&format!("/site/{}/api?t=search&q=x", ix.site)), 10).expect("site feed").body.len()
    };
    overhead(
        &mut cs,
        "B3",
        &format!("local overhead per search, Generic Torznab site, 100 items ({} kB)", bytes / 1000),
        "torznab",
        500,
    );
    fn search(t: &str) -> String {
        format!("t=search&q={t}")
    }
    fn rss(_: &str) -> String {
        "t=search".to_string()
    }
    let cases = cs
        .iter()
        .map(|c| vec![PagedCase::new("search", &c.torznab[0], search), PagedCase::new("rss", &c.torznab[1], rss)])
        .collect();
    let label = format!(
        "paged search on a Generic Torznab site that pages itself: {B3_PAGED_ROWS} items at the site, offset=0 then offset={APP_PAGE} (limit={APP_PAGE}) 2 s later: upstream requests per paged search"
    );
    paged_searches(&mut cs, cases, B3_PAGED_ROWS, F2_ROUNDS, "B", "B3-paged", &label);
    for c in cs.iter_mut() {
        c.sut.proc.stop();
        c.sut = (c.restart)();
        c.last_hit.clear();
        std::thread::sleep(HOST_SPACING);
        let ixs = c.torznab[2..12].to_vec();
        let after = first_searches(c, &ixs);
        c.run.dist(
            "B",
            "B3-restart",
            "first search of a Generic Torznab indexer after a restart of the system, 100 items, 10 indexers",
            "ms",
            &after.0,
            after.1,
        );
    }
    eprintln!("  (B3 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// B6's indexers: 30 native PassThePopcorn indexers of the mock's PTP-style site, a round of 30
/// like B1's, every indexer searched at most every [`PTP_SPACING`].
const B6: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 30,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// Row B6: the local overhead of a native tracker's search, PassThePopcorn's JSON
/// API as the mock plays it (`sites::json_page_ptp`: 100 torrents in 40 films, the fields Prowlarr
/// reads), measured as B1 (rounds of 30, one search per indexer each, client time minus the
/// mock's service time) but with a round every 4.5 s, the tracker's own limit between two
/// requests (4 s) with room, so that no search waits inside either system.
fn native_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, B6, b, date)).collect();
    let bytes = {
        let ix = cs[0].ptp[0].clone();
        cs[0].wait_turn(&ix);
        let r = http::get(
            &format!("{}torrents.php?action=advanced&json=noredirect&searchstr=x", site_url("ptp", 1, "", false)),
            10,
        )
        .expect("PTP site page");
        assert_eq!(r.status, 200, "PTP site page: {}", r.status);
        r.body.len()
    };
    overhead(
        &mut cs,
        "B6",
        &format!(
            "local overhead per search, native PassThePopcorn tracker (its JSON API's shape), 100 torrents in 40 films ({} kB)",
            bytes / 1000
        ),
        "ptp",
        500,
    );
    eprintln!("  (B6 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// B7's indexers: 30 native AvistaZ indexers of the mock's AvistaZ-style site, a round of 30
/// like B6's, every indexer searched at most every [`AVISTAZ_SPACING`].
const B7: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 30,
    torrentday: 0,
    tamilmv: 0,
};

const B7_NOTE: &str = "on a start with 30 native AvistaZ indexers of the mock's AvistaZ-style site (`style` `avistaz`: its API's page of 50 torrents, a token login, the token required), each at a host of its own, each logged in by one search before the rows; rounds of 30 every 6.6 s (the tracker's own limit is 6.1 s).";

/// One search of every AvistaZ indexer of each system, unmeasured, the first alone and the rest at
/// once (dredgr's waits
/// the tracker's 6.1 s between its login and its search): dredgr logs in on its first search
/// (Prowlarr did when the indexer was added and tested), so that no measured search carries a
/// login.
fn log_in_first(cs: &mut [Ctx]) {
    for c in cs.iter_mut() {
        let ixs = c.avistaz.clone();
        let urls: Vec<(String, String)> =
            ixs.iter().map(|ix| (ix.site.clone(), c.feed_url(ix, &format!("t=search&q={}", token("w"))))).collect();
        let first = |(site, url): &(String, String)| {
            let r = http::get(url, 60).expect("first search");
            assert_eq!((r.status, items(&r.body)), (200, 50), "{site}: first search {:.300}", r.body);
        };
        // One alone first: Prowlarr's first searches at once fail on a key of its `Config` table
        // they all insert ("UNIQUE constraint failed: Config.Key").
        first(&urls[0]);
        std::thread::scope(|s| {
            for u in &urls[1..] {
                s.spawn(move || first(u));
            }
        });
        let done = Instant::now();
        for ix in &ixs {
            c.last_hit.insert(ix.id, done);
        }
    }
}

/// Row B7: the local overhead of an AvistaZ-family search (`sites::json_page_avistaz`:
/// the API's page of 50 torrents, the fields Prowlarr reads), measured as B6 with a round every
/// 6.6 s, the tracker's own limit (6.1 s) with room.
fn avistaz_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, B7, b, date)).collect();
    log_in_first(&mut cs);
    let bytes = {
        let ix = cs[0].avistaz[0].clone();
        cs[0].wait_turn(&ix);
        let url = format!("{}api/v1/jackett/torrents?in=1&type=0&limit=50&search=x", site_url("avistaz", 1, "", false));
        let r = http::request("GET", &url, &[("Authorization", &format!("Bearer {AVISTAZ_TOKEN}"))], None, 10)
            .expect("AvistaZ site page");
        assert_eq!(r.status, 200, "AvistaZ site page: {}", r.status);
        r.body.len()
    };
    overhead(
        &mut cs,
        "B7",
        &format!(
            "local overhead per search, native AvistaZ tracker (its JSON API's shape), 50 torrents ({} kB)",
            bytes / 1000
        ),
        "avistaz",
        500,
    );
    eprintln!("  (B7 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// B8's indexers: 30 native TorrentDay indexers of the mock's TorrentDay-style site, a round of 30
/// like B6's, every indexer searched at most every [`HOST_SPACING`] (TorrentDay sets no limit of
/// its own; Prowlarr's default and dredgr's are 2 s).
const B8: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 30,
    tamilmv: 0,
};

const B8_NOTE: &str = "on a start with 30 native TorrentDay indexers of the mock's TorrentDay-style site (`style` `torrentday`: one answer of 100 torrents in the recorded rows' shape, the cookie required), each at a host of its own; rounds of 30 every 2.1 s (the tracker sets no limit of its own; 2 s is the default).";

/// Row B8: the local overhead of a TorrentDay search (`sites::json_page_torrentday`: the
/// site's list of 100 torrents, the fields Prowlarr converts), measured as B6.
fn torrentday_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, B8, b, date)).collect();
    let bytes = {
        let ix = cs[0].torrentday[0].clone();
        cs[0].wait_turn(&ix);
        let url = format!("{}t.json?11;96;7;34;q=x", site_url("torrentday", 1, "", false));
        let r = http::request("GET", &url, &[("Cookie", TORRENTDAY_COOKIE)], None, 10).expect("TorrentDay site page");
        assert_eq!(r.status, 200, "TorrentDay site page: {}", r.status);
        r.body.len()
    };
    overhead(
        &mut cs,
        "B8",
        &format!(
            "local overhead per search, native TorrentDay tracker (its JSON search's shape), 100 torrents ({} kB)",
            bytes / 1000
        ),
        "torrentday",
        500,
    );
    eprintln!("  (B8 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// B9's indexers: 30 native 1TamilMV indexers of the mock's 1TamilMV-style site, dredgr at its
/// default deadline (95 s), as a search that reads its topic pages one at a time takes longer than
/// the bench's 35 s.
const B9: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: true,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 30,
};

/// Topics the mock's search API answers for every term: the most the tracker reads per search
/// (`MAX_TOPICS` in `dredgr_native::tamilmv`), each page holding three releases.
const B9_TOPICS: usize = 20;
const B9_LATENCY_MS: u64 = 100;
/// A request's extra delay, in `[0, B9_JITTER_MS]` (the mock's `jitter_ms`).
const B9_JITTER_MS: u64 = 100;
/// Rounds of B9: one search of every indexer at once each.
const B9_ROUNDS: usize = 3;
/// How long an indexer rests between two of its searches: past the longest a search's last
/// request keeps the site's host (five topic pages at the tracker's 1.1 s), so that no search
/// waits for the one before it.
const B9_REST: Duration = Duration::from_secs(6);

const B9_NOTE: &str = "on a start with 30 native 1TamilMV indexers of the mock's 1TamilMV-style site (`style` `tamilmv`: the search API's 20 topics for every term, new ones for each term, a topic page of three releases), each at a host of its own, every request answered after 100 ms and up to 100 ms more; dredgr at its default deadline (95 s); rounds of 30 searches at once, an indexer resting 6 s between two of its searches; the whole search timed, its host spacing included.";

/// Row B9: how long a search takes that reads its pages several at a time, 1TamilMV's (the
/// search API, then a page per topic): rounds of one search of every indexer at once, the
/// builds in turns, each search's client time from its question to its answer (host spacing and
/// the site's latency included, as a user waits for them). The extra holds the site's requests
/// per search and how long from the first to the last.
fn tamilmv_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, B9, b, date)).collect();
    let mut ms: Vec<Vec<f64>> = vec![Vec::new(); cs.len()];
    let mut requests: Vec<Vec<usize>> = vec![Vec::new(); cs.len()];
    let mut spans: Vec<Vec<f64>> = vec![Vec::new(); cs.len()];
    let mut free = vec![Instant::now(); cs.len()];
    for round in 0..B9_ROUNDS {
        for k in turns(cs.len(), round) {
            sleep_until(free[k]);
            let c = &cs[k];
            let searches: Vec<(&str, String, String)> = c
                .tamilmv
                .iter()
                .map(|ix| {
                    let t = token("m");
                    (ix.site.as_str(), c.feed_url(ix, &format!("t=search&q={t}")), t)
                })
                .collect();
            let mark = log_mark();
            let asked: Vec<(String, Reply)> = std::thread::scope(|s| {
                let handles: Vec<_> = searches
                    .into_iter()
                    .map(|(site, url, t)| {
                        s.spawn(move || {
                            let r = http::get(&url, 120).unwrap_or_else(|e| panic!("{site}: search: {e}"));
                            assert_eq!(
                                (r.status, items(&r.body)),
                                (200, B9_TOPICS * 3),
                                "{site}: search {:.300}",
                                r.body
                            );
                            (t, r)
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().expect("search thread")).collect()
            });
            free[k] = Instant::now() + B9_REST;
            let log = mock_log_since(mark);
            for (t, r) in &asked {
                ms[k].push(r.total_ms());
                // Every request of a search holds its term: the search API's in its query, the
                // topic pages' in their slugs.
                let at: Vec<u64> = log
                    .iter()
                    .filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(t.as_str())))
                    .filter_map(|e| e["recv_us"].as_u64())
                    .collect();
                requests[k].push(at.len());
                spans[k].push(
                    (at.iter().max().copied().unwrap_or(0) - at.iter().min().copied().unwrap_or(0)) as f64 / 1000.0,
                );
            }
        }
    }
    for (k, c) in cs.iter_mut().enumerate() {
        spans[k].sort_by(f64::total_cmp);
        let extra = json!({
            "site_requests_per_search": requests[k].iter().sum::<usize>() as f64 / requests[k].len() as f64,
            "first_to_last_request_ms_p50": percentile(&spans[k], 50.0).round(),
            "first_to_last_request_ms_max": spans[k].last().copied().unwrap_or(0.0).round(),
        });
        ms[k].sort_by(f64::total_cmp);
        c.run.dist(
            "search",
            "B9",
            &format!(
                "whole search, native 1TamilMV tracker: the search API and {B9_TOPICS} topic pages, 100-200 ms each"
            ),
            "ms",
            &ms[k],
            extra,
        );
    }
    eprintln!("  (B9 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// E's indexers: D1's mix of 25 JSON and 25 HTML ones, each of a definition of its own as a
/// user's are (Prowlarr mixes up indexers that share one); dredgr at its default
/// deadline (95 s), the one a user's search is bounded by (E1-hang).
const E: Profile = Profile {
    json: 25,
    html: 25,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: true,
    own_definitions: true,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// E1's measured aggregate searches, after one unmeasured one (the first contact with every site).
const E1_SEARCHES: usize = 20;

/// E1-hang's aggregate searches, and how long its client waits for one: Prowlarr's per-indexer
/// wait is the unknown it measures, so the client waits well past the apps' 100 s.
const E1_HANG_SEARCHES: usize = 3;
const E1_HANG_CLIENT_S: u64 = 200;

/// E2's measured streamed searches, after E1's (the sites already known).
const E2_SEARCHES: usize = 20;

/// The URL of one aggregate search over these indexers, as a user's search page sends it, every
/// indexer by id: Prowlarr's `/api/v1/search` (its search page's call,
/// `docs/research/prowlarr-surface.md`), dredgr's `/dredgr/v1/search`.
fn aggregate_url(c: &Ctx, ixs: &[Indexer], token: &str) -> String {
    let ids: String = ixs.iter().map(|ix| format!("&indexerIds={}", ix.id)).collect();
    let path = if c.run.system == "prowlarr" { "/api/v1/search" } else { "/dredgr/v1/search" };
    format!("{}{path}?query={token}&type=search{ids}", c.sut.base)
}

/// The mock's log entries of one search's token.
fn token_log(mark: u64, token: &str) -> Vec<Value> {
    mock_log_since(mark).into_iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(token))).collect()
}

/// One aggregate search, answered whole (E1): both systems through the same client, the API key
/// in the `X-Api-Key` header.
fn aggregate_search(c: &mut Ctx, ixs: &[Indexer], timeout_s: u64) -> (String, Result<Reply, String>, Vec<Value>) {
    for ix in ixs {
        c.wait_turn(ix);
    }
    let mark = log_mark();
    let token = token("e");
    let reply = http::request("GET", &aggregate_url(c, ixs, &token), &[("X-Api-Key", &c.sut.key)], None, timeout_s);
    for ix in ixs {
        c.last_hit.insert(ix.id, Instant::now());
    }
    let log = token_log(mark, &token);
    (token, reply, log)
}

/// A streamed search's reply and its events, each with when it came.
type Streamed = Result<(Reply, Vec<SseEvent>), String>;

/// One aggregate search as server-sent events (E2, dredgr only): the reply, every event with
/// when it came, and the mock's log of its token.
fn streamed_search(c: &mut Ctx, ixs: &[Indexer], timeout_s: u64) -> (Streamed, Vec<Value>) {
    for ix in ixs {
        c.wait_turn(ix);
    }
    let mark = log_mark();
    let token = token("e");
    let url = format!("{}&apikey={}", aggregate_url(c, ixs, &token), c.sut.key);
    let reply = http::get_pieces(&url, "text/event-stream", timeout_s).map(|(r, arrivals)| {
        let events = sse_events(&r.body, &arrivals);
        (r, events)
    });
    for ix in ixs {
        c.last_hit.insert(ix.id, Instant::now());
    }
    (reply, token_log(mark, &token))
}

/// One server-sent event and when its last byte came (Unix microseconds).
struct SseEvent {
    name: String,
    data: Value,
    at_us: u64,
}

/// The events of a stream (`event: <name>` and `data: <json>` lines, a blank line after each),
/// each timed by the first piece that held its end; `arrivals` as [`http::get_pieces`] gives.
fn sse_events(body: &str, arrivals: &[(usize, u64)]) -> Vec<SseEvent> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = body[at..].find("\n\n") {
        let (text, end) = (&body[at..at + i], at + i + 2);
        at = end;
        let at_us = arrivals.iter().find(|a| a.0 >= end).map_or(u64::MAX, |a| a.1);
        let name = text.lines().find_map(|l| l.strip_prefix("event: ")).unwrap_or("message").to_string();
        let data = text
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .and_then(|d| serde_json::from_str(d).ok())
            .unwrap_or(Value::Null);
        out.push(SseEvent { name, data, at_us });
    }
    out
}

/// What one aggregate search did, against the client's reply and the mock's log of its token.
struct AggregateSeen {
    /// The reply arrived, 200, a JSON array.
    ok: Option<String>,
    items: usize,
    /// Indexers with results in the reply, and the fewest and most results of one of them.
    indexers_with_results: usize,
    per_indexer: (usize, usize),
    distinct_guids: usize,
    /// Upstream requests to the healthy sites, to the hung ones, and to sites outside the search.
    healthy_requests: usize,
    hung_requests: usize,
    elsewhere: usize,
    /// Healthy sites asked other than exactly once.
    healthy_not_once: usize,
    /// dredgr's answer: how many indexers' parts had each status (`ok`, `timedOut`, `backoff`,
    /// ...); Prowlarr's names none. And the messages of parts not `ok`, each once.
    statuses: BTreeMap<String, usize>,
    messages: std::collections::BTreeSet<String>,
    /// From the client's send: first and last upstream request received, last healthy answer sent.
    first_recv_ms: f64,
    last_recv_ms: f64,
    slowest_healthy_ms: f64,
    total_ms: f64,
}

fn aggregate_seen(ixs: &[Indexer], hung: &[bool], reply: &Result<Reply, String>, log: &[Value]) -> AggregateSeen {
    let (sent, total_ms) = match reply {
        Ok(r) => (r.sent_us, r.total_ms()),
        Err(_) => (log.iter().filter_map(|e| e["recv_us"].as_u64()).min().unwrap_or(0), f64::NAN),
    };
    let since = |us: u64| (us.saturating_sub(sent)) as f64 / 1000.0;
    let mut seen = AggregateSeen {
        ok: None,
        items: 0,
        indexers_with_results: 0,
        per_indexer: (0, 0),
        distinct_guids: 0,
        healthy_requests: 0,
        hung_requests: 0,
        elsewhere: 0,
        healthy_not_once: 0,
        statuses: BTreeMap::new(),
        messages: Default::default(),
        first_recv_ms: log.iter().filter_map(|e| e["recv_us"].as_u64()).min().map_or(f64::NAN, since),
        last_recv_ms: log.iter().filter_map(|e| e["recv_us"].as_u64()).max().map_or(f64::NAN, since),
        slowest_healthy_ms: f64::NAN,
        total_ms,
    };
    let mut slowest = 0;
    for (ix, &is_hung) in ixs.iter().zip(hung) {
        let mine: Vec<&Value> = log.iter().filter(|e| e["site"] == ix.site.as_str()).collect();
        if is_hung {
            seen.hung_requests += mine.len();
            continue;
        }
        seen.healthy_requests += mine.len();
        seen.healthy_not_once += usize::from(mine.len() != 1);
        slowest = mine.iter().filter_map(|e| e["resp_us"].as_u64()).fold(slowest, u64::max);
    }
    seen.elsewhere = log.iter().filter(|e| !ixs.iter().any(|ix| e["site"] == ix.site.as_str())).count();
    if slowest > 0 {
        seen.slowest_healthy_ms = since(slowest);
    }
    match reply {
        Err(e) => seen.ok = Some(format!("{e:.80}")),
        Ok(r) if r.status != 200 => seen.ok = Some(format!("http {} {:.80}", r.status, r.body)),
        Ok(r) => match serde_json::from_str::<Value>(&r.body)
            .ok()
            .and_then(|v| aggregate_releases(&v, &mut seen.statuses, &mut seen.messages))
        {
            None => seen.ok = Some(format!("not an aggregate search's answer: {:.80}", r.body)),
            Some(items) => {
                seen.items = items.len();
                let mut by: BTreeMap<u64, usize> = BTreeMap::new();
                for i in &items {
                    *by.entry(i["indexerId"].as_u64().unwrap_or(0)).or_default() += 1;
                }
                seen.indexers_with_results = by.len();
                seen.per_indexer = (by.values().copied().min().unwrap_or(0), by.values().copied().max().unwrap_or(0));
                seen.distinct_guids =
                    items.iter().filter_map(|i| i["guid"].as_str()).collect::<std::collections::HashSet<_>>().len();
            }
        },
    }
    seen
}

/// Every release of an aggregate search's answer, each with its `indexerId`: Prowlarr's is an
/// array of them; dredgr's is `{"indexers":[{id, status, message, releases}]}`, whose
/// statuses are counted into `statuses` and messages kept in `messages`.
fn aggregate_releases(
    answer: &Value,
    statuses: &mut BTreeMap<String, usize>,
    messages: &mut std::collections::BTreeSet<String>,
) -> Option<Vec<Value>> {
    if let Some(items) = answer.as_array() {
        return Some(items.clone());
    }
    let mut out = Vec::new();
    for part in answer["indexers"].as_array()? {
        *statuses.entry(part["status"].as_str().unwrap_or("?").to_string()).or_default() += 1;
        if let Some(m) = part["message"].as_str() {
            messages.insert(m.to_string());
        }
        for r in part["releases"].as_array()? {
            let mut r = r.clone();
            r["indexerId"] = part["id"].clone();
            out.push(r);
        }
    }
    Some(out)
}

/// E, aggregate search, alone (`cargo xtask bench e-prowlarr`): one
/// search over all 50 indexers of `E`, their sites at D6's latency mix (60 ms to 1.5 s, 10%
/// jitter; every latency on five sites), as a user's search page asks it.
/// 1. E1: what the system adds to the slowest healthy indexer: the reply's arrival minus the
///    last healthy site's answer (target: 20 ms at most). One unmeasured search first, then
///    `E1_SEARCHES`, each when every site's host spacing has passed.
/// 2. E1-hang: the same search with 10 of the 50 sites never answering: when the reply comes,
///    with what, and whether later searches still wait for them (`E1_HANG_SEARCHES`).
///
/// 3. E2 (dredgr only; Prowlarr's search API answers once, with everything): the same search as
///    server-sent events (`Accept: text/event-stream`), `E2_SEARCHES` of them after E1's: the
///    first indexer's event minus the fastest site's answer (target: 5 ms at most); as extras
///    every event against its own site's answer, and the `end` event against the slowest.
///
/// E1 and E2 are measured with every site healthy, E1-hang last: its hung sites leave their
/// indexers in back-off.
fn aggregate_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, E, b, date)).collect();
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    for c in cs.iter_mut() {
        let ixs: Vec<Indexer> = c.json.iter().chain(&c.html).cloned().collect();
        for (i, ix) in ixs.iter().enumerate() {
            let (latency_ms, jitter_ms) = d6_latency(i);
            configure(ix, json!({"total": 100, "latency_ms": latency_ms, "jitter_ms": jitter_ms}));
        }
        let healthy = vec![false; ixs.len()];
        let mut overheads = Vec::new();
        let (mut walls, mut slowest, mut first_recv, mut last_recv) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut items, mut with_results, mut per_indexer, mut guids) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut failures, mut not_once, mut elsewhere) = (BTreeMap::<String, usize>::new(), 0, 0);
        let mut statuses = BTreeMap::<String, usize>::new();
        let mut warmup = Value::Null;
        let mut first_body = String::new();
        for n in 0..=E1_SEARCHES {
            let (_, reply, log) = aggregate_search(c, &ixs, 100);
            let s = aggregate_seen(&ixs, &healthy, &reply, &log);
            if n == 0 {
                warmup = json!({"total_ms": r1(s.total_ms), "slowest_healthy_ms": r1(s.slowest_healthy_ms), "items": s.items, "failed": s.ok});
                if let Ok(r) = &reply {
                    first_body = r.body.clone();
                }
                continue;
            }
            not_once += s.healthy_not_once;
            elsewhere += s.elsewhere;
            for (k, n) in &s.statuses {
                *statuses.entry(k.clone()).or_default() += n;
            }
            if let Some(f) = s.ok {
                *failures.entry(f).or_default() += 1;
                continue;
            }
            overheads.push(s.total_ms - s.slowest_healthy_ms);
            walls.push(s.total_ms);
            slowest.push(s.slowest_healthy_ms);
            first_recv.push(s.first_recv_ms);
            last_recv.push(s.last_recv_ms);
            items.push(s.items);
            with_results.push(s.indexers_with_results);
            per_indexer.push(s.per_indexer);
            guids.push(s.distinct_guids);
        }
        let sample = serde_json::from_str::<Value>(&first_body).ok().and_then(|v| match v.as_array() {
            Some(a) => a.first().cloned(),
            None => v["indexers"].as_array()?.iter().find_map(|p| p["releases"].get(0).cloned()),
        });
        let fields: Vec<String> =
            sample.as_ref().and_then(Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default();
        let p50 = |v: &[f64]| if v.is_empty() { Value::Null } else { json!(r1(percentile(v, 50.0))) };
        let range = |v: &[usize]| json!([v.iter().copied().min(), v.iter().copied().max()]);
        let extra = json!({
            "searches": E1_SEARCHES,
            "failures": failures,
            "total_ms_p50": p50(&walls),
            "total_ms_max": walls.iter().copied().fold(f64::NAN, f64::max),
            "slowest_healthy_ms_p50": p50(&slowest),
            "first_upstream_request_ms_p50": p50(&first_recv),
            "last_upstream_request_ms_p50": p50(&last_recv),
            "items_min_max": range(&items),
            "indexers_with_results_min_max": range(&with_results),
            "results_per_indexer_min_max": [per_indexer.iter().map(|p| p.0).min(), per_indexer.iter().map(|p| p.1).max()],
            "distinct_guids_min_max": range(&guids),
            "healthy_sites_not_asked_once": not_once,
            "requests_to_other_sites": elsewhere,
            "statuses": statuses,
            "warmup": warmup,
            "release_fields": fields,
            "reply_kb": first_body.len() / 1000,
        });
        assert!(!overheads.is_empty(), "E1: no aggregate search succeeded: {failures:?}");
        c.run.dist("E", "E1", "aggregate search over 50 indexers (25 JSON, 25 HTML) at 60 ms to 1.5 s: reply after the slowest healthy indexer's answer", "ms", &overheads, extra);
        if c.run.system != "prowlarr" {
            streamed_rows(c, &ixs);
        }

        let hung: Vec<bool> = (0..ixs.len()).map(|i| i % 5 == 0).collect();
        for (i, (ix, &h)) in ixs.iter().zip(&hung).enumerate() {
            let (latency_ms, jitter_ms) = d6_latency(i);
            configure(
                ix,
                json!({"total": 100, "latency_ms": latency_ms, "jitter_ms": jitter_ms, "fault": if h { "hang" } else { "none" }}),
            );
        }
        let (mut walls, mut each) = (Vec::new(), Vec::new());
        for _ in 0..E1_HANG_SEARCHES {
            let (_, reply, log) = aggregate_search(c, &ixs, E1_HANG_CLIENT_S);
            let s = aggregate_seen(&ixs, &hung, &reply, &log);
            let wall = if s.total_ms.is_nan() { (E1_HANG_CLIENT_S * 1000) as f64 } else { s.total_ms };
            walls.push(wall);
            each.push(json!({
                "total_ms": r1(wall),
                "failed": s.ok,
                "items": s.items,
                "indexers_with_results": s.indexers_with_results,
                "slowest_healthy_ms": r1(s.slowest_healthy_ms),
                "requests_to_hung_sites": s.hung_requests,
                "statuses": s.statuses,
                "messages": s.messages,
                "healthy_sites_not_asked_once": s.healthy_not_once,
            }));
        }
        for ix in &ixs {
            configure(ix, json!({"total": 100}));
        }
        c.run.dist(
            "E",
            "E1-hang",
            &format!("aggregate search as E1 with 10 of the 50 sites never answering: reply after (client waits {E1_HANG_CLIENT_S} s)"),
            "ms",
            &walls,
            json!({"searches": each}),
        );
    }
    eprintln!("  (E with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// E2 (see [`aggregate_only`]) on dredgr: `E2_SEARCHES` streamed searches over `ixs`, every site
/// healthy.
fn streamed_rows(c: &mut Ctx, ixs: &[Indexer]) {
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let ms = |a: u64, b: u64| (a as f64 - b as f64) / 1000.0;
    let (mut firsts, mut each, mut ends, mut walls) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut failures, mut statuses) = (BTreeMap::<String, usize>::new(), BTreeMap::<String, usize>::new());
    let (mut first_not_fastest, mut not_once, mut events_not_once, mut releases) = (0, 0, 0, Vec::new());
    for _ in 0..E2_SEARCHES {
        let (reply, log) = streamed_search(c, ixs, 100);
        // Each site's answer (the mock's `resp_us`, the client's clock), by indexer id.
        let mut answered: HashMap<u64, u64> = HashMap::new();
        for ix in ixs {
            let mine: Vec<&Value> = log.iter().filter(|e| e["site"] == ix.site.as_str()).collect();
            not_once += usize::from(mine.len() != 1);
            if let Some(us) = mine.iter().filter_map(|e| e["resp_us"].as_u64()).max() {
                answered.insert(ix.id, us);
            }
        }
        let (r, events) = match reply {
            Ok((r, events)) if r.status == 200 && r.header("content-type") == Some("text/event-stream") => (r, events),
            Ok((r, _)) => {
                *failures
                    .entry(format!("http {} {:?} {:.80}", r.status, r.header("content-type"), r.body))
                    .or_default() += 1;
                continue;
            }
            Err(e) => {
                *failures.entry(format!("{e:.80}")).or_default() += 1;
                continue;
            }
        };
        let parts: Vec<&SseEvent> = events.iter().filter(|e| e.name == "indexer").collect();
        let end = events.iter().find(|e| e.name == "end");
        let (Some(first), Some(end), Some((&fastest_id, &fastest)), Some(&slowest)) =
            (parts.first(), end, answered.iter().min_by_key(|(_, us)| **us), answered.values().max())
        else {
            *failures
                .entry(format!("events {:?}", events.iter().map(|e| e.name.as_str()).collect::<Vec<_>>()))
                .or_default() += 1;
            continue;
        };
        let mut ids: Vec<u64> = parts.iter().filter_map(|e| e.data["id"].as_u64()).collect();
        ids.sort_unstable();
        ids.dedup();
        events_not_once += usize::from(ids.len() != parts.len() || ids.len() != ixs.len());
        first_not_fastest += usize::from(first.data["id"].as_u64() != Some(fastest_id));
        firsts.push(ms(first.at_us, fastest));
        for e in &parts {
            *statuses.entry(e.data["status"].as_str().unwrap_or("?").to_string()).or_default() += 1;
            if let Some(us) = e.data["id"].as_u64().and_then(|id| answered.get(&id)) {
                each.push(ms(e.at_us, *us));
            }
        }
        ends.push(ms(end.at_us, slowest));
        walls.push(r.total_ms());
        releases.push(end.data["releases"].as_u64().unwrap_or(0));
    }
    assert!(!firsts.is_empty(), "E2: no streamed search succeeded: {failures:?}");
    let p = |v: &[f64], q: f64| json!(r1(percentile(v, q)));
    let extra = json!({
        "searches": E2_SEARCHES,
        "failures": failures,
        "first_event_not_the_fastest_site": first_not_fastest,
        "each_event_after_its_site_ms": {"p50": p(&each, 50.0), "p99": p(&each, 99.0), "max": r1(each.iter().copied().fold(f64::NAN, f64::max)), "events": each.len()},
        "end_event_after_slowest_site_ms": {"p50": p(&ends, 50.0), "max": r1(ends.iter().copied().fold(f64::NAN, f64::max))},
        "total_ms_p50": p(&walls, 50.0),
        "releases_min_max": [releases.iter().copied().min(), releases.iter().copied().max()],
        "statuses": statuses,
        "healthy_sites_not_asked_once": not_once,
        "searches_without_one_event_per_indexer": events_not_once,
    });
    c.run.dist(
        "E",
        "E2",
        "aggregate search as E1 over server-sent events: first indexer's event after the fastest site's answer",
        "ms",
        &firsts,
        extra,
    );
}

/// One search on each of these indexers, one after the other (each its host's first request in a
/// host spacing): the client's times, and as extras each search's upstream requests (caps
/// fetches among them).
fn first_searches(c: &mut Ctx, ixs: &[Indexer]) -> (Vec<f64>, Value) {
    let (mut ms, mut upstream, mut caps) = (Vec::new(), Vec::new(), Vec::new());
    for ix in ixs {
        c.wait_turn(ix);
        let mark = log_mark();
        let r = c.search(ix, &token("w"), 30).expect("first search");
        assert_eq!((r.status, items(&r.body)), (200, 100), "first search of {}: {:.300}", ix.site, r.body);
        ms.push(r.total_ms());
        // The site's answers have been sent once the client has the feed, so the log is complete.
        let log = mock_log_since(mark);
        let mine: Vec<&Value> = log.iter().filter(|e| e["site"] == ix.site.as_str()).collect();
        upstream.push(mine.len());
        caps.push(mine.iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains("t=caps"))).count());
    }
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    (
        ms.clone(),
        json!({"upstream_requests": upstream, "caps_requests": caps, "all_ms": ms.iter().map(|&v| r1(v)).collect::<Vec<_>>()}),
    )
}

/// The session cookie of the login sites when a run starts.
const LOGIN_COOKIE: &str = "sid=bench1";

/// C2's searches per case (logins and session checks per 100 searches).
const C2_SEARCHES: usize = 100;

/// C2-expired: different searches sent at once right after the site ended the session, and how
/// many times.
const C2_BURST: usize = 5;
const C2_EXPIRY_ROUNDS: usize = 3;

/// C2's indexers: three login sites (results, no results, session ending). The default
/// deadline: after a session ends, a burst's searches and logins queue at one site for longer
/// than the bench's 35 s if each search logs in on its own.
const C2: Profile = Profile {
    json: 0,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 3,
    default_deadline: true,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// What a login site was asked: searches (`browse.php`), logins (`takelogin.php`), the login's
/// redirect (`welcome.php`), session checks (`index.php`, the login test's page), login pages
/// (`login.php`), anything else; and the statuses of the searches.
#[derive(Default)]
struct LoginCounts {
    searches: usize,
    logins: usize,
    welcome: usize,
    checks: usize,
    login_pages: usize,
    other: Vec<String>,
    search_statuses: BTreeMap<u16, usize>,
}

impl LoginCounts {
    fn of(log: &[Value], site: &str) -> LoginCounts {
        let mut c = LoginCounts::default();
        let prefix = format!("/site/{site}/");
        for e in log.iter().filter(|e| e["site"] == site) {
            let uri = e["uri"].as_str().unwrap_or_default();
            let path = uri.strip_prefix(&prefix).unwrap_or(uri);
            let path = path.split('?').next().unwrap_or_default();
            match (e["method"].as_str().unwrap_or_default(), path) {
                ("GET", "browse.php") => {
                    c.searches += 1;
                    *c.search_statuses.entry(e["status"].as_u64().unwrap_or(0) as u16).or_default() += 1;
                }
                ("POST", "takelogin.php") => c.logins += 1,
                ("GET", "welcome.php") => c.welcome += 1,
                ("GET", "index.php") => c.checks += 1,
                ("GET", "login.php") => c.login_pages += 1,
                (m, _) => c.other.push(format!("{m} {path}")),
            }
        }
        c
    }

    fn json(&self) -> Value {
        json!({
            "search_requests": self.searches,
            "search_statuses": self.search_statuses.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>(),
            "logins": self.logins,
            "login_redirects_followed": self.welcome,
            "session_checks": self.checks,
            "login_page_requests": self.login_pages,
            "other_requests": self.other,
        })
    }
}

/// What the clients of some searches got: statuses, items per answer, times.
fn client_summary(replies: &[Result<Reply, String>]) -> Value {
    let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
    let mut items_seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut ms: Vec<f64> = Vec::new();
    for r in replies {
        match r {
            Ok(r) => {
                *statuses.entry(r.status.to_string()).or_default() += 1;
                *items_seen.entry(items(&r.body).to_string()).or_default() += 1;
                ms.push(r.total_ms());
            }
            Err(e) => *statuses.entry(format!("client error: {e}")).or_default() += 1,
        }
    }
    ms.sort_by(f64::total_cmp);
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    json!({
        "statuses": statuses,
        "items_per_answer": items_seen,
        "ms_p50": ms.get(ms.len() / 2).copied().map(r2),
        "ms_max": ms.last().copied().map(r2),
    })
}

/// C2, logins and session checks: three indexers of `dredgrbenchlogin` (an
/// HTML site behind a `post` login whose pages all carry the login test's logout link), each on
/// its own site, measured at the same time.
///
/// * `C2`: 100 searches, each 2.1 s after the last answer, with results; the session stays valid. Value: logins per
///   100 searches (target 1: the first search's, as neither system has a session at start;
///   Prowlarr's add-time test logged in before the run, counted in the extras of nothing).
///   Extras: session checks (`index.php`), search requests, then the system is restarted and one
///   more search shows whether the session outlived the restart.
/// * `C2-empty`: the same, every search finding nothing (a logged-in page without rows): a
///   search that finds nothing must not cost a login.
/// * `C2-expired`: three times, the site ends the session (new cookie), then 5 different
///   searches arrive at once. Value: logins per burst (target 1); extras: search requests, what
///   the clients got.
fn login_economy(cs: &mut [Ctx]) {
    struct Sys {
        base: String,
        key: String,
        steady: Indexer,
        empty: Indexer,
        expiry: Indexer,
    }
    let url = |s: &Sys, ix: &Indexer, params: &str| format!("{}/{}/api?{params}&apikey={}", s.base, ix.id, s.key);
    let systems: Vec<Sys> = cs
        .iter()
        .map(|c| Sys {
            base: c.sut.base.clone(),
            key: c.sut.key.clone(),
            steady: c.login[0].clone(),
            empty: c.login[1].clone(),
            expiry: c.login[2].clone(),
        })
        .collect();
    let mut start = Instant::now();
    for (c, s) in cs.iter().zip(&systems) {
        configure(&s.empty, login_site(LOGIN_COOKIE, 0));
        for ix in [&s.steady, &s.empty, &s.expiry] {
            start = start.max(c.free_at(ix));
        }
    }
    sleep_until(start);
    let mark = log_mark();
    type Replies = Vec<Result<Reply, String>>;
    type Rounds = Vec<(Value, Replies)>;
    let results: Vec<(Replies, Replies, Rounds)> = std::thread::scope(|scope| {
        let handles: Vec<_> = systems
            .iter()
            .map(|s| {
                let series = |ix: &Indexer| {
                    let ix = ix.clone();
                    // Each search 2.1 s after the last answer: the first search's login takes
                    // three more turns at the site, and searches sent on a fixed beat would queue
                    // behind it for most of the run.
                    scope.spawn(move || {
                        let mut next = start;
                        (0..C2_SEARCHES)
                            .map(|_| {
                                sleep_until(next);
                                let r = http::get(&url(s, &ix, &format!("t=search&q={}", token("l"))), 150);
                                next = Instant::now() + HOST_SPACING;
                                r
                            })
                            .collect::<Vec<_>>()
                    })
                };
                let steady = series(&s.steady);
                let empty = series(&s.empty);
                let expiry = scope.spawn(move || {
                    let mut rounds: Rounds = Vec::new();
                    for round in 0..C2_EXPIRY_ROUNDS {
                        configure(&s.expiry, login_site(&format!("sid=expired{round}"), 100));
                        std::thread::sleep(HOST_SPACING);
                        let round_mark = log_mark();
                        let t = Instant::now();
                        let replies: Vec<Result<Reply, String>> = std::thread::scope(|burst| {
                            let hs: Vec<_> = (0..C2_BURST)
                                .map(|_| {
                                    burst.spawn(|| {
                                        http::get(&url(s, &s.expiry, &format!("t=search&q={}", token("e"))), 150)
                                    })
                                })
                                .collect();
                            hs.into_iter().map(|h| h.join().expect("thread")).collect()
                        });
                        let wall_ms = (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
                        std::thread::sleep(HOST_SPACING);
                        let log = mock_log_since(round_mark);
                        let recv: Vec<u64> = log
                            .iter()
                            .filter(|e| e["site"] == s.expiry.site.as_str())
                            .filter_map(|e| e["recv_us"].as_u64())
                            .collect();
                        let offsets: Vec<f64> = recv.iter().map(|&r| ((r - recv[0]) as f64 / 1000.0).round()).collect();
                        let mut v = LoginCounts::of(&log, &s.expiry.site).json();
                        v["wall_ms"] = json!(wall_ms);
                        v["upstream_offsets_ms"] = json!(offsets);
                        v["clients"] = client_summary(&replies);
                        rounds.push((v, replies));
                    }
                    rounds
                });
                (steady, empty, expiry)
            })
            .collect();
        handles
            .into_iter()
            .map(|(a, b, e)| (a.join().expect("thread"), b.join().expect("thread"), e.join().expect("thread")))
            .collect()
    });
    let log = mock_log_since(mark);
    for (c, s) in cs.iter().zip(&systems) {
        let mine: Vec<&Value> = log
            .iter()
            .filter(|e| [&s.steady.site, &s.empty.site, &s.expiry.site].iter().any(|site| e["site"] == site.as_str()))
            .collect();
        let path = rig::run_dir().join(format!(
            "c2-{}{}.json",
            c.sut.name,
            if one_login_definition() { "-one-definition" } else { "" }
        ));
        let _ = std::fs::write(&path, serde_json::to_string_pretty(&mine).unwrap_or_default());
        eprintln!("  C2's upstream requests: {}", path.display());
    }
    let mut after_restart: Vec<Value> = Vec::new();
    for (c, s) in cs.iter_mut().zip(&systems) {
        configure(&s.expiry, login_site(LOGIN_COOKIE, 100));
        configure(&s.empty, login_site(LOGIN_COOKIE, 100));
        c.sut.proc.stop();
        c.sut = (c.restart)();
        std::thread::sleep(HOST_SPACING);
        let restart_mark = log_mark();
        let reply = http::get(
            &format!("{}/{}/api?t=search&q={}&apikey={}", c.sut.base, s.steady.id, token("r"), c.sut.key),
            150,
        );
        std::thread::sleep(HOST_SPACING);
        let mut v = LoginCounts::of(&mock_log_since(restart_mark), &s.steady.site).json();
        v["client"] = client_summary(&[reply]);
        after_restart.push(v);
    }
    for (((c, s), (steady, empty, rounds)), restart) in cs.iter_mut().zip(&systems).zip(results).zip(after_restart) {
        let steady_counts = LoginCounts::of(&log, &s.steady.site);
        let mut extra = steady_counts.json();
        extra["clients"] = client_summary(&steady);
        extra["first_search_after_restart"] = restart;
        c.run.value(
            "C",
            "C2",
            &format!("logins per {C2_SEARCHES} searches with a valid session, each 2.1 s after the last answer, HTML site behind a post login (session checks in the extras)"),
            "logins",
            steady_counts.logins as f64 * 100.0 / C2_SEARCHES as f64,
            extra,
        );
        let empty_counts = LoginCounts::of(&log, &s.empty.site);
        let mut extra = empty_counts.json();
        extra["clients"] = client_summary(&empty);
        c.run.value(
            "C",
            "C2-empty",
            &format!("the same, every search finding nothing (a logged-in page without rows): logins per {C2_SEARCHES} searches"),
            "logins",
            empty_counts.logins as f64 * 100.0 / C2_SEARCHES as f64,
            extra,
        );
        let logins: usize = rounds.iter().map(|(v, _)| v["logins"].as_u64().unwrap_or(0) as usize).sum();
        c.run.value(
            "C",
            "C2-expired",
            &format!("the site ends the session, then {C2_BURST} different searches at once ({C2_EXPIRY_ROUNDS} times): logins per burst"),
            "logins",
            logins as f64 / C2_EXPIRY_ROUNDS as f64,
            json!({"rounds": rounds.into_iter().map(|(v, _)| v).collect::<Vec<_>>()}),
        );
    }
}

/// C2 alone (`cargo xtask bench c2`): three login sites.
fn login_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, C2, b, date)).collect();
    login_economy(&mut cs);
    eprintln!("  (C2 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// D5's indexers: one HTML site per case (HTML like the failure matrix's spares).
const D5: Profile = Profile {
    json: 0,
    html: 2,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: true,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// D5's burst: 20 different searches to one indexer at once.
const D5_BURST: usize = 20;

/// The `Retry-After` of D5's sites, in seconds: the window inside which they must not be asked
/// again. The failure matrix's 429 case uses the same.
const D5_RETRY_AFTER_S: u64 = 120;

/// D5's cases: row id, label, and the site's answer to every request.
fn d5_cases() -> [(&'static str, String, Value); 2] {
    [
        (
            "D5",
            format!(
                "burst of {D5_BURST} to a site answering 429 with Retry-After {D5_RETRY_AFTER_S}: upstream requests inside its window after the first"
            ),
            json!({"status": 429, "retry_after_s": D5_RETRY_AFTER_S}),
        ),
        (
            "D5-date",
            format!(
                "the same with Retry-After as an HTTP date {D5_RETRY_AFTER_S} s ahead: upstream requests inside its window after the first"
            ),
            json!({"status": 429, "retry_after_date_s": D5_RETRY_AFTER_S}),
        ),
    ]
}

/// D5, 429 with `Retry-After`: each system started with one site per case.
/// The site answers every request 429 with a `Retry-After` of 120 s (seconds, or an HTTP date).
/// A burst of 20 different searches to its indexer, then, 3 s after the last answer, a second
/// burst of 20, well inside the window. The row's value is the number of requests that reached
/// the site within 120 s of the first one, not counting it (target 0); the extras hold what the
/// clients were told in each burst (status, `Retry-After`, the error document) and how long
/// they waited, since the apps back off for the `Retry-After` they are given. dredgr runs with
/// its default deadline here (`D5`), Prowlarr as always.
fn retry_burst(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, D5, b, date)).collect();
    let fleet = Fleet::new(D5_BURST);
    for (n, (id, label, site)) in d5_cases().into_iter().enumerate() {
        for c in cs.iter_mut() {
            let ix = c.html[n].clone();
            configure(&ix, site.clone());
            // Prowlarr tested the indexer against its site when it was added.
            sleep_until(Instant::now() + HOST_SPACING);
            let mark = log_mark();
            let burst = |c: &Ctx| -> Value {
                let urls: Vec<(String, u64)> =
                    (0..D5_BURST).map(|_| (c.feed_url(&ix, &format!("t=search&q={}", token("r"))), 150)).collect();
                let t = Instant::now();
                let answers = fleet.run(urls);
                let wall = t.elapsed().as_secs_f64() * 1000.0;
                let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
                let mut retry_after: BTreeMap<String, usize> = BTreeMap::new();
                let mut ms: Vec<f64> = Vec::new();
                let mut bodies: BTreeMap<String, usize> = BTreeMap::new();
                for a in &answers {
                    match a {
                        Ok(r) => {
                            *statuses.entry(r.status.to_string()).or_default() += 1;
                            *retry_after.entry(r.header("Retry-After").unwrap_or("none").to_string()).or_default() += 1;
                            // The error documents differ only in their time of day.
                            let body: String = r.body.chars().filter(|ch| !ch.is_ascii_digit()).take(200).collect();
                            *bodies.entry(body.replace('\n', " ")).or_default() += 1;
                            ms.push(r.total_ms());
                        }
                        Err(e) => *statuses.entry(format!("client error: {e}")).or_default() += 1,
                    }
                }
                ms.sort_by(f64::total_cmp);
                let r1 = |x: f64| (x * 10.0).round() / 10.0;
                json!({
                    "statuses": statuses,
                    "retry_after": retry_after,
                    "bodies_without_digits": bodies,
                    "answer_ms_p50": ms.get(ms.len() / 2).copied().map(r1),
                    "answer_ms_max": ms.last().copied().map(r1),
                    "wall_ms": r1(wall),
                })
            };
            let first = burst(c);
            std::thread::sleep(Duration::from_secs(3));
            let second = burst(c);
            let log = mock_log_since(mark);
            let recv: Vec<u64> =
                log.iter().filter(|e| e["site"] == ix.site.as_str()).filter_map(|e| e["recv_us"].as_u64()).collect();
            let offsets_ms: Vec<f64> = recv.iter().map(|&t| ((t - recv[0]) as f64 / 1000.0).round()).collect();
            let inside = offsets_ms.iter().skip(1).filter(|&&o| o < (D5_RETRY_AFTER_S * 1000) as f64).count();
            c.run.value(
                "D",
                id,
                &label,
                "requests",
                inside as f64,
                json!({"upstream_requests": recv.len(), "upstream_offsets_ms": offsets_ms, "first_burst": first, "second_burst": second}),
            );
        }
    }
    drop(fleet);
    eprintln!("  (D5 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// D8's indexers: one HTML site per certificate case, all over HTTPS.
const D8: Profile = Profile {
    json: 0,
    html: 5,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: true,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// D8's searches per case, `HOST_SPACING` apart.
const D8_SEARCHES: usize = 5;

/// D8's cases: row id, label, the certificate the site's connections get (the mock's `tls`).
fn d8_cases() -> [(&'static str, &'static str, &'static str); 5] {
    [
        ("D8-good", "the rig CA's certificate for the site's address (control: the search works over HTTPS)", "good"),
        ("D8-unknown-ca", "a certificate for the site's address from a CA the system does not trust", "unknown_ca"),
        ("D8-self-signed", "a self-signed certificate for the site's address", "self_signed"),
        ("D8-expired", "the rig CA's certificate for the site's address, expired in 2021", "expired"),
        ("D8-wrong-name", "the rig CA's certificate for another name (wrong.invalid)", "wrong_name"),
    ]
}

/// The mock's handshake count so far: what arrives later is read with `handshakes_since`.
fn handshake_mark() -> u64 {
    mock("GET", "/__mock/stats", None).json()["handshakes"].as_u64().expect("handshakes")
}

fn handshakes_since(mark: u64) -> Vec<Value> {
    mock("GET", &format!("/__mock/handshakes?since={mark}"), None)
        .json()
        .as_array()
        .cloned()
        .expect("handshakes are an array")
}

/// D8, a certificate the system cannot trust: each system started
/// with one HTTPS site per case, all trusted while the indexers are added (Prowlarr tests each
/// over HTTPS then, which also shows it trusts the rig CA). Then the site's certificate is set to
/// the case's (its idle connections closed by the mock) and the indexer is searched
/// `D8_SEARCHES` times, `HOST_SPACING` apart. The row's value is the TLS handshakes the site saw
/// over those searches (one per search at most; fewer once the indexer backs off); the extras
/// hold, per search, what the client was told, how long it waited, the handshakes and their
/// failure reasons, and the requests that reached the site (none but in the control).
fn cert_failures(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, D8, b, date)).collect();
    for (n, (id, label, cert)) in d8_cases().into_iter().enumerate() {
        for c in cs.iter_mut() {
            let ix = c.html[n].clone();
            let address = format!("127.0.2.{}", n + 1);
            configure(&ix, json!({"total": 100, "host": address, "tls": cert}));
            sleep_until(Instant::now() + HOST_SPACING);
            let TlsSearches { searches, handshakes, requests, .. } = tls_searches(c, &ix, &address, D8_SEARCHES);
            let mut extra = json!({"certificate": cert, "address": address, "searches": searches, "requests_reaching_site": requests});
            if c.sut.name == "prowlarr" {
                // Its record of the indexer's failures: the back-off the apps meet next.
                let status = api(&c.sut, "GET", "/api/v1/indexerstatus", None).json();
                extra["indexer_status"] = status
                    .as_array()
                    .and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id).cloned())
                    .unwrap_or(Value::Null);
            }
            c.run.value(
                "D",
                id,
                &format!("{label}: TLS handshakes over {D8_SEARCHES} searches {} s apart", HOST_SPACING.as_secs_f64()),
                "handshakes",
                handshakes as f64,
                extra,
            );
        }
    }
    eprintln!("  (D8 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// What `n` searches of one HTTPS indexer, `HOST_SPACING` apart, met.
struct TlsSearches {
    /// Per search: what the client was told, how long it waited, the handshakes and their
    /// failure reasons, the requests that reached the site.
    searches: Vec<Value>,
    handshakes: usize,
    requests: usize,
    /// Searches answered 200 with the site's 100 items.
    answered: usize,
}

fn tls_searches(c: &Ctx, ix: &Indexer, address: &str, n: usize) -> TlsSearches {
    let mut out = TlsSearches { searches: Vec::new(), handshakes: 0, requests: 0, answered: 0 };
    for k in 0..n {
        if k > 0 {
            sleep_until(Instant::now() + HOST_SPACING);
        }
        let (hmark, lmark) = (handshake_mark(), log_mark());
        let t = Instant::now();
        let answer = c.search(ix, &token("t"), 120);
        let ms = (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
        // Late handshakes of this search (a retry after the answer) belong to it too.
        std::thread::sleep(Duration::from_millis(200));
        let hs: Vec<Value> = handshakes_since(hmark).into_iter().filter(|h| h["name"] == address).collect();
        let reached = mock_log_since(lmark).iter().filter(|e| e["site"] == ix.site.as_str()).count();
        out.handshakes += hs.len();
        out.requests += reached;
        let told = match &answer {
            Ok(r) => {
                if r.status == 200 && items(&r.body) == 100 {
                    out.answered += 1;
                }
                let body: String = r.body.chars().filter(|ch| !ch.is_ascii_digit()).take(240).collect();
                json!({"status": r.status, "items": items(&r.body), "body_without_digits": body.replace('\n', " ")})
            }
            Err(e) => json!({"client_error": e}),
        };
        out.searches.push(json!({
            "answer": told,
            "ms": ms,
            "handshakes": hs.len(),
            "handshake_errors": hs.iter().filter_map(|h| h["error"].as_str()).collect::<Vec<_>>(),
            "tls_versions": hs.iter().filter_map(|h| h["version"].as_str()).collect::<Vec<_>>(),
            "proxied_handshakes": hs.iter().filter(|h| h["proxied"] == true).count(),
            "requests_reaching_site": reached,
        }));
    }
    out
}

/// D8t's indexers: one HTML site per case, each of a definition of its own, all over HTTPS.
const D8T: Profile = Profile {
    json: 0,
    html: 11,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: true,
    torznab: 0,
    tls: true,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// D8t's searches per case, `HOST_SPACING` apart.
const D8T_SEARCHES: usize = 3;

/// Which thumbprint a D8t case's definition lists.
#[derive(Clone, Copy)]
enum Listed {
    /// The site's own certificate's, as the upstream definitions do.
    Own,
    /// The same, in capitals.
    OwnUpper,
    /// Its issuer's (the CA in the chain the site sends).
    Issuer,
    /// A certificate's the site does not send (one made for another address).
    Other,
    /// Nothing: no `certificates` in the definition.
    Nothing,
}

/// D8t's cases, site `n + 1` each: row id, label, the certificate (the mock's `tls`), what the
/// definition lists, and the address whose certificate the site sends instead of its own.
/// The last two cases' sites are reached by a name (`D8T_NAMED`), the others by address.
fn d8t_cases() -> [(&'static str, &'static str, &'static str, Listed, Option<&'static str>); 11] {
    [
        (
            "D8t-self-signed",
            "a self-signed certificate, its thumbprint in the definition's `certificates`",
            "self_signed",
            Listed::Own,
            None,
        ),
        (
            "D8t-expired",
            "the rig CA's certificate, expired in 2021, its thumbprint listed",
            "expired",
            Listed::Own,
            None,
        ),
        (
            "D8t-wrong-name",
            "the rig CA's certificate for another name (wrong.invalid), its thumbprint listed",
            "wrong_name",
            Listed::Own,
            None,
        ),
        (
            "D8t-unknown-ca",
            "a certificate from a CA the system does not trust, its thumbprint listed",
            "unknown_ca",
            Listed::Own,
            None,
        ),
        (
            "D8t-upper",
            "a self-signed certificate, its thumbprint listed in capitals",
            "self_signed",
            Listed::OwnUpper,
            None,
        ),
        (
            "D8t-issuer",
            "a certificate from a CA the system does not trust, the CA's thumbprint listed (not the site's)",
            "unknown_ca",
            Listed::Issuer,
            None,
        ),
        (
            "D8t-other",
            "a self-signed certificate, another certificate's thumbprint listed",
            "self_signed",
            Listed::Other,
            None,
        ),
        (
            "D8t-good",
            "the rig CA's certificate for the site (trusted), another certificate's thumbprint listed",
            "good",
            Listed::Other,
            None,
        ),
        (
            "D8t-scope",
            "the self-signed certificate of D8t-self-signed's site, served here; this definition lists nothing (does another definition's exception count?)",
            "self_signed",
            Listed::Nothing,
            Some("127.0.2.1"),
        ),
        (
            "D8t-named",
            "a self-signed certificate for a site reached by name (localhost), its thumbprint listed",
            "self_signed",
            Listed::Own,
            None,
        ),
        (
            "D8t-named-unlisted",
            "the same self-signed certificate for localhost, this definition listing nothing (control: is it the thumbprint or the name?)",
            "self_signed",
            Listed::Nothing,
            None,
        ),
    ]
}

/// D8t's sites reached by a name, from this site number on, and the name: the one name every
/// machine resolves to loopback. One case at a time has the name as its mock `host`.
const D8T_NAMED: (usize, &str) = (10, "localhost");

/// The name a D8t site's connections are logged and certified under: its address, or its name.
fn d8t_host(n: usize) -> String {
    if n + 1 >= D8T_NAMED.0 { D8T_NAMED.1.to_string() } else { format!("127.0.2.{}", n + 1) }
}

/// The thumbprints (site's first) of the certificate the mock serves `name` as `tls`.
fn mock_thumbprints(name: &str, tls: &str) -> Vec<String> {
    let r = mock("GET", &format!("/__mock/cert?name={name}&tls={tls}"), None);
    r.json()["sha1"].as_array().expect("thumbprints").iter().map(|v| v.as_str().expect("hex").to_string()).collect()
}

/// D8t, the definitions' `certificates`: per case an HTML site
/// over HTTPS and a definition of its own listing a thumbprint (`d8t_cases`). Each system is
/// started with every site trusted (Prowlarr tests each while adding it), then each site's
/// certificate is set to its case and the indexer searched `D8T_SEARCHES` times, `HOST_SPACING`
/// apart. The row's value is the searches answered with the site's 100 items; the extras hold
/// what each search met (as D8's) and the thumbprint listed.
fn cert_exceptions(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let cases = d8t_cases();
    let mut listed = std::collections::BTreeMap::new();
    for (n, &(_, _, cert, which, served_as)) in cases.iter().enumerate() {
        let address = d8t_host(n);
        let own = mock_thumbprints(served_as.unwrap_or(&address), cert);
        let print = match which {
            Listed::Own => own[0].clone(),
            Listed::OwnUpper => own[0].to_uppercase(),
            Listed::Issuer => own.get(1).expect("an issuer in the chain").clone(),
            Listed::Other => mock_thumbprints("127.0.2.99", "self_signed")[0].clone(),
            Listed::Nothing => continue,
        };
        listed.insert(n + 1, vec![print]);
    }
    *DEF_CERTIFICATES.lock().expect("certificates lock") = listed.clone();
    for i in D8T_NAMED.0..=D8T.html {
        SITE_NAMES.lock().expect("names lock").insert(i, D8T_NAMED.1.to_string());
    }
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, D8T, b, date)).collect();
    DEF_CERTIFICATES.lock().expect("certificates lock").clear();
    SITE_NAMES.lock().expect("names lock").clear();
    for (n, (id, label, cert, _, served_as)) in cases.into_iter().enumerate() {
        for c in cs.iter_mut() {
            let ix = c.html[n].clone();
            let address = d8t_host(n);
            let mut site = json!({"total": 100, "host": address, "tls": cert});
            if let Some(other) = served_as {
                site["tls_as"] = json!(other);
            }
            configure(&ix, site);
            sleep_until(Instant::now() + HOST_SPACING);
            let s = tls_searches(c, &ix, &address, D8T_SEARCHES);
            // The name is the next case's host.
            configure(&ix, json!({"total": 100}));
            let mut extra = json!({
                "certificate": cert,
                "address": address,
                "served_as": served_as,
                "listed": listed.get(&(n + 1)),
                "served_sha1": mock_thumbprints(served_as.unwrap_or(&address), cert),
                "searches": s.searches,
                "handshakes": s.handshakes,
                "requests_reaching_site": s.requests,
            });
            if c.sut.name == "prowlarr" {
                let status = api(&c.sut, "GET", "/api/v1/indexerstatus", None).json();
                extra["indexer_status"] = status
                    .as_array()
                    .and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id).cloned())
                    .unwrap_or(Value::Null);
                // Its certificate validation setting (Settings, General), as the run had it.
                extra["certificate_validation"] =
                    api(&c.sut, "GET", "/api/v1/config/host", None).json()["certificateValidation"].clone();
            }
            c.run.value(
                "D",
                id,
                &format!(
                    "{label}: searches answered with the site's 100 items, of {D8T_SEARCHES} {} s apart",
                    HOST_SPACING.as_secs_f64()
                ),
                "searches",
                s.answered as f64,
                extra,
            );
        }
    }
    eprintln!("  (D8t with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// Prowlarr's certificate validation settings (Settings, General), in the order D8v measures them.
const D8V_SETTINGS: [&str; 3] = ["enabled", "disabledForLocalAddresses", "disabled"];

/// D8v's searches per case and setting, `HOST_SPACING` apart.
const D8V_SEARCHES: usize = 2;

/// One D8v case: the row id's tail, a label, the host as written in the site's URL, the
/// certificate the site sends there, and whether the system reaches it through its HTTP proxy
/// (the mock's `CONNECT`: addresses the namespace does not have).
struct D8vCase {
    id: &'static str,
    label: &'static str,
    host: String,
    cert: &'static str,
    proxied: bool,
}

/// D8v's cases: the hosts a "local addresses" rule could cover and some it must not. Direct ones
/// first (the system resolves and connects itself), then through the proxy. The machine's own
/// name is a case only where it resolves to a loopback address (Debian's `127.0.1.1`).
fn d8v_cases() -> Vec<D8vCase> {
    let case = |id, label, host: &str, cert, proxied| D8vCase { id, label, host: host.to_string(), cert, proxied };
    let mut out = vec![
        case(
            "direct-good",
            "control: the rig CA's certificate at 127.0.2.1, reached directly",
            "127.0.2.1",
            "good",
            false,
        ),
        case("localhost", "a self-signed certificate at `localhost`", "localhost", "self_signed", false),
        case(
            "localhost-wrong-name",
            "a certificate for another name (wrong.invalid) at `localhost`",
            "localhost",
            "wrong_name",
            false,
        ),
        case("127.0.0.1", "a self-signed certificate at 127.0.0.1", "127.0.0.1", "self_signed", false),
        case(
            "127.x",
            "a self-signed certificate at 127.0.2.4 (loopback, not 127.0.0.1)",
            "127.0.2.4",
            "self_signed",
            false,
        ),
        case("::1", "a self-signed certificate at [::1]", "[::1]", "self_signed", false),
        case(
            "ip6-localhost",
            "a self-signed certificate at `ip6-localhost` (a name for ::1 alone, /etc/hosts)",
            "ip6-localhost",
            "self_signed",
            false,
        ),
    ];
    if let Some(name) = own_loopback_name() {
        out.push(case(
            "own-name",
            "a self-signed certificate at the machine's own name (a loopback address other than 127.0.0.1, /etc/hosts)",
            &name,
            "self_signed",
            false,
        ));
    }
    out.extend([
        case("proxy-good", "control: the rig CA's certificate at 198.51.100.7, through the proxy", "198.51.100.7", "good", true),
        case("proxy-127.x", "a self-signed certificate at 127.0.2.12, through the proxy (against 127.x: does the proxy change the rule?)", "127.0.2.12", "self_signed", true),
        case("10/8", "a self-signed certificate at 10.77.0.1, through the proxy", "10.77.0.1", "self_signed", true),
        case("172.16/12", "a self-signed certificate at 172.16.5.1, through the proxy", "172.16.5.1", "self_signed", true),
        case("192.168/16", "a self-signed certificate at 192.168.7.1, through the proxy", "192.168.7.1", "self_signed", true),
        case("100.64/10", "a self-signed certificate at 100.64.3.1 (shared address space, CGNAT and Tailscale), through the proxy", "100.64.3.1", "self_signed", true),
        case("169.254/16", "a self-signed certificate at 169.254.9.1 (link-local), through the proxy", "169.254.9.1", "self_signed", true),
        case("fc00::/7", "a self-signed certificate at [fd12:3456::1] (IPv6 unique local), through the proxy", "[fd12:3456::1]", "self_signed", true),
        case("fe80::/10", "a self-signed certificate at [fe80::1] (IPv6 link-local), through the proxy", "[fe80::1]", "self_signed", true),
        case("public", "a self-signed certificate at 203.0.113.7 (a public address), through the proxy", "203.0.113.7", "self_signed", true),
        case("public-v6", "a self-signed certificate at [2001:db8::7] (a public IPv6 address), through the proxy", "[2001:db8::7]", "self_signed", true),
        case("unresolved", "a self-signed certificate at `site.example` (a name that does not resolve in the rig), through the proxy", "site.example", "self_signed", true),
        case("unresolved-good", "control: the rig CA's certificate at `site.example` (a name that does not resolve in the rig), through the proxy", "site.example", "good", true),
    ]);
    out
}

/// The machine's own name, where it resolves to loopback addresses only and is not `localhost`.
fn own_loopback_name() -> Option<String> {
    use std::net::ToSocketAddrs as _;
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?.trim().to_string();
    let addrs: Vec<std::net::SocketAddr> = (name.as_str(), 443).to_socket_addrs().ok()?.collect();
    (!name.is_empty() && name != "localhost" && !addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback()))
        .then_some(name)
}

/// The name the mock's handshake log gives a host: its server name, or the address without
/// brackets.
fn handshake_name(host: &str) -> String {
    host.trim_start_matches('[').trim_end_matches(']').to_string()
}

/// D9's cases: row id, label, the site's kind, the mock's `encoding` (none: the plain control
/// of that kind). Each case has a site of its own; every site serves its kind's control site's
/// pages (`pages_of`), so every case's titles can be compared with the control's.
fn d9_cases() -> [(&'static str, &'static str, &'static str, Option<&'static str>); 22] {
    [
        ("D9-plain", "no Content-Encoding (control)", "json", None),
        ("D9-gzip", "gzip, Content-Length of the compressed bytes", "json", Some("gzip")),
        ("D9-gzip-chunked", "gzip in chunked transfer", "json", Some("gzip_chunked")),
        (
            "D9-gzip-named",
            "gzip whose header has a file name, a comment and an extra field",
            "json",
            Some("gzip_named"),
        ),
        ("D9-x-gzip", "x-gzip", "json", Some("x_gzip")),
        ("D9-gzip-upper", "GZIP (capitals)", "json", Some("gzip_upper")),
        ("D9-br", "br (quality 5, 4 MB window)", "json", Some("br")),
        ("D9-deflate", "deflate as a zlib stream (RFC 9110)", "json", Some("deflate")),
        ("D9-deflate-raw", "deflate as raw deflate data (no zlib wrapper)", "json", Some("deflate_raw")),
        ("D9-gzip-br", "gzip, br: gzip first, then brotli", "json", Some("gzip_br")),
        ("D9-identity", "identity", "json", Some("identity")),
        ("D9-unknown", "zstd named, the body plain (a coding the client cannot decode)", "json", Some("unknown_label")),
        ("D9-gzip-plain", "gzip named, the body plain", "json", Some("gzip_plain")),
        ("D9-gzip-corrupt", "gzip, 16 bytes in the middle damaged", "json", Some("gzip_corrupt")),
        ("D9-gzip-truncated", "gzip cut in half (HTTP framing whole)", "json", Some("gzip_truncated")),
        ("D9-gzip-bad-crc", "gzip with a wrong CRC-32", "json", Some("gzip_bad_crc")),
        ("D9-gzip-trailing", "gzip followed by 22 bytes that are not gzip", "json", Some("gzip_trailing")),
        ("D9-gzip-multi", "gzip as two members, half the body each", "json", Some("gzip_multi")),
        ("D9-br-truncated", "br cut in half", "json", Some("br_truncated")),
        ("D9-html-plain", "HTML, no Content-Encoding (control)", "html", None),
        ("D9-html-gzip-truncated", "HTML, gzip cut in half (HTTP framing whole)", "html", Some("gzip_truncated")),
        ("D9-html-br-truncated", "HTML, br cut in half (HTTP framing whole)", "html", Some("br_truncated")),
    ]
}

/// D9's searches per case, `HOST_SPACING` apart (the second shows a back-off after a failure).
const D9_SEARCHES: usize = 2;

/// The `<title>`s of a feed's items, in order.
fn titles(body: &str) -> Vec<String> {
    body.split("<item>")
        .skip(1)
        .filter_map(|i| i.split("<title>").nth(1).and_then(|t| t.split("</title>").next()).map(str::to_string))
        .collect()
}

/// D9, compressed answers: one site per case, its pages
/// and torrent files sent with the case's `Content-Encoding` whatever the request asked for
/// (`encode.rs` in the mock). Per case `D9_SEARCHES` searches `HOST_SPACING` apart, then a grab
/// of the first item when a search gave links. The row's value is the searches answered with the
/// control's 100 titles, in order; the extras hold per search what the client was told, the
/// requests that reached the site and the `Accept-Encoding` they carried, and the grab's outcome
/// (status, size, whether the bytes are the plain torrent).
fn encodings(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let cases = d9_cases();
    let json_cases = cases.iter().filter(|c| c.2 == "json").count();
    let profile = Profile {
        json: json_cases,
        html: cases.len() - json_cases,
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: false,
        dl: 0,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, profile, b, date)).collect();
    for c in cs.iter_mut() {
        let mut want: HashMap<&str, Vec<String>> = HashMap::new();
        for (n, (id, label, kind, encoding)) in cases.into_iter().enumerate() {
            let at = cases[..n].iter().filter(|c| c.2 == kind).count();
            let ix = c.of(kind)[at].clone();
            let control = c.of(kind)[0].site.clone();
            configure(
                &ix,
                json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES, "pages_of": control, "encoding": encoding}),
            );
            sleep_until(Instant::now() + HOST_SPACING);
            let mut searches = Vec::new();
            let mut answered = 0;
            let mut link: Option<String> = None;
            for k in 0..D9_SEARCHES {
                if k > 0 {
                    sleep_until(Instant::now() + HOST_SPACING);
                }
                let mark = log_mark();
                let t = Instant::now();
                let answer = c.search(&ix, &token("z"), 60);
                let ms = (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
                std::thread::sleep(Duration::from_millis(200));
                let reached: Vec<Value> =
                    mock_log_since(mark).into_iter().filter(|e| e["site"] == ix.site.as_str()).collect();
                let asked: Vec<Value> = reached
                    .iter()
                    .map(|e| {
                        e["headers"]
                            .as_array()
                            .and_then(|h| h.iter().find(|kv| kv[0] == "accept-encoding"))
                            .map_or(Value::Null, |kv| kv[1].clone())
                    })
                    .collect();
                let told = match &answer {
                    Ok(r) => {
                        let got = titles(&r.body);
                        if encoding.is_none() && r.status == 200 && got.len() == 100 {
                            want.entry(kind).or_insert_with(|| got.clone());
                        }
                        let same = want.get(kind).is_some_and(|w| *w == got);
                        if r.status == 200 && same {
                            answered += 1;
                        }
                        if link.is_none() {
                            link = grab_links_any(&r.body).into_iter().next();
                        }
                        let body: String = r.body.chars().filter(|ch| !ch.is_ascii_digit()).take(300).collect();
                        json!({"status": r.status, "items": items(&r.body), "titles_as_control": same, "body_without_digits": body.replace('\n', " ")})
                    }
                    Err(e) => json!({"client_error": e}),
                };
                searches.push(json!({"answer": told, "ms": ms, "requests_reaching_site": reached.len(), "accept_encoding": asked}));
            }
            let grab = match &link {
                None => Value::Null,
                Some(link) => {
                    sleep_until(Instant::now() + HOST_SPACING);
                    match http::get_bytes(link, 60) {
                        Ok((reply, body)) => json!({
                            "status": reply.status,
                            "bytes": body.len(),
                            "plain_torrent": body.len() == H1_TORRENT_BYTES && body.starts_with(b"d8:announce") && body.ends_with(b"ee"),
                            "content_encoding": reply.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-encoding")).map(|(_, v)| v.clone()),
                            "start": String::from_utf8_lossy(&body[..body.len().min(60)]).chars().filter(|ch| !ch.is_ascii_digit()).collect::<String>(),
                        }),
                        Err(e) => json!({"client_error": e}),
                    }
                }
            };
            let mut extra = json!({"encoding": encoding, "searches": searches, "grab": grab});
            if c.sut.name == "prowlarr" {
                let status = api(&c.sut, "GET", "/api/v1/indexerstatus", None).json();
                extra["indexer_status"] = status
                    .as_array()
                    .and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id).cloned())
                    .unwrap_or(Value::Null);
            }
            c.run.value(
                "D",
                id,
                &format!(
                    "{label}: searches answered with the control's 100 titles, of {D9_SEARCHES} {} s apart",
                    HOST_SPACING.as_secs_f64()
                ),
                "searches",
                answered as f64,
                extra,
            );
        }
    }
    eprintln!("  (D9 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// The download links of a feed's items, unescaped, in order.
fn grab_links_any(body: &str) -> Vec<String> {
    body.split("<item>")
        .skip(1)
        .filter_map(|item| {
            item.split("<enclosure url=\"").nth(1).and_then(|l| l.split('"').next()).map(|l| l.replace("&amp;", "&"))
        })
        .collect()
}

/// D8v, Prowlarr's certificate validation setting: which hosts
/// a certificate the system's trust refuses passes at, per setting. One start with one HTML site
/// per case and setting (all of one definition), every one trusted while added; Prowlarr's HTTP
/// proxy is the mock (`proxyBypassLocalAddresses` off, so every request goes through it), set
/// before the indexers are added. Per setting: the setting put, then each case's site gets its
/// host and certificate (no session resumption) and is searched `D8V_SEARCHES` times, the
/// direct cases with the proxy off, the proxied ones with it on. Value: searches answered with
/// the site's 100 items; the extras hold each search's handshakes (and how many came through the
/// proxy) and the setting as read back.
fn cert_validation(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    if systems.iter().all(|&(s, _)| s == System::Dredgr) {
        return cert_validation_dredgr(systems, date);
    }
    let started = Instant::now();
    let cases = d8v_cases();
    let html = cases.len() * D8V_SETTINGS.len();
    let profile = Profile {
        json: 0,
        html,
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: true,
        dl: 0,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    for (k, _) in D8V_SETTINGS.iter().enumerate() {
        for (n, case) in cases.iter().enumerate() {
            SITE_NAMES.lock().expect("names lock").insert(k * cases.len() + n + 1, case.host.clone());
        }
    }
    let proxy_on = json!({"proxyEnabled": true, "proxyType": "http", "proxyHostname": "127.0.0.1", "proxyPort": rig::MOCK_PORT, "proxyBypassFilter": "", "proxyBypassLocalAddresses": false});
    *PROWLARR_HOST.lock().expect("host settings lock") = Some(proxy_on.clone());
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, profile, b, date)).collect();
    *PROWLARR_HOST.lock().expect("host settings lock") = None;
    SITE_NAMES.lock().expect("names lock").clear();
    for c in cs.iter_mut() {
        assert!(c.sut.name == "prowlarr", "dredgr's D8v runs in `cert_validation_dredgr`");
        for (k, setting) in D8V_SETTINGS.iter().enumerate() {
            let mut proxy: Option<bool> = None;
            for (n, case) in cases.iter().enumerate() {
                if proxy != Some(case.proxied) {
                    let mut changes = if case.proxied { proxy_on.clone() } else { json!({"proxyEnabled": false}) };
                    changes["certificateValidation"] = json!(setting);
                    prowlarr_host_settings(&c.sut, &changes);
                    proxy = Some(case.proxied);
                }
                let ix = c.html[k * cases.len() + n].clone();
                let name = handshake_name(&case.host);
                configure(&ix, json!({"total": 100, "host": name, "tls": case.cert, "tls_resume": false}));
                sleep_until(Instant::now() + HOST_SPACING);
                let s = tls_searches(c, &ix, &name, D8V_SEARCHES);
                // The host is the next case's (two cases share `localhost`).
                configure(&ix, json!({"total": 100}));
                let status = api(&c.sut, "GET", "/api/v1/indexerstatus", None).json();
                let shown =
                    if case.id == "own-name" { "(the machine's own name)".to_string() } else { case.host.clone() };
                let extra = json!({
                    "setting": setting,
                    "host": shown,
                    "certificate": case.cert,
                    "through_proxy": case.proxied,
                    "searches": s.searches,
                    "handshakes": s.handshakes,
                    "requests_reaching_site": s.requests,
                    "indexer_status": status.as_array().and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id).cloned()).unwrap_or(Value::Null),
                    "certificate_validation": api(&c.sut, "GET", "/api/v1/config/host", None).json()["certificateValidation"].clone(),
                });
                let label = format!(
                    "{}; validation `{setting}`: searches answered with the site's 100 items, of {D8V_SEARCHES} {} s apart",
                    case.label,
                    HOST_SPACING.as_secs_f64()
                );
                c.run.value("D", &format!("D8v-{setting}-{}", case.id), &label, "searches", s.answered as f64, extra);
            }
        }
    }
    eprintln!("  (D8v with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// dredgr's D8v: its certificate validation setting (`certificate_validation` in
/// its configuration file, read at start) per host kind. dredgr has no HTTP proxy, so only the
/// direct cases run (the proxied ones are Prowlarr's; dredgr's local rule judges the address the
/// connection reached, tested on addresses in `tls::tests`). One start per setting, one HTML
/// site per direct case; otherwise as Prowlarr's: each site gets its host and certificate (no
/// session resumption) and is searched `D8V_SEARCHES` times. The rows of the three starts make
/// one run.
fn cert_validation_dredgr(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let cases: Vec<D8vCase> = d8v_cases().into_iter().filter(|c| !c.proxied).collect();
    let profile = Profile {
        json: 0,
        html: cases.len(),
        spare: 0,
        spare_kind: "html",
        login: 0,
        default_deadline: false,
        own_definitions: false,
        torznab: 0,
        tls: true,
        dl: 0,
        ptp: 0,
        avistaz: 0,
        torrentday: 0,
        tamilmv: 0,
    };
    let mut runs = Vec::new();
    for &(system, build) in systems {
        let mut run: Option<Run> = None;
        for setting in D8V_SETTINGS {
            for (n, case) in cases.iter().enumerate() {
                SITE_NAMES.lock().expect("names lock").insert(n + 1, case.host.clone());
            }
            *DREDGR_SERVICE.lock().expect("service settings lock") = Some(json!({"certificate_validation": setting}));
            let mut c = Ctx::setup(system, profile, build, date);
            *DREDGR_SERVICE.lock().expect("service settings lock") = None;
            SITE_NAMES.lock().expect("names lock").clear();
            for (n, case) in cases.iter().enumerate() {
                let ix = c.html[n].clone();
                let name = handshake_name(&case.host);
                configure(&ix, json!({"total": 100, "host": name, "tls": case.cert, "tls_resume": false}));
                sleep_until(Instant::now() + HOST_SPACING);
                let s = tls_searches(&c, &ix, &name, D8V_SEARCHES);
                configure(&ix, json!({"total": 100}));
                let shown =
                    if case.id == "own-name" { "(the machine's own name)".to_string() } else { case.host.clone() };
                let extra = json!({
                    "setting": setting,
                    "host": shown,
                    "certificate": case.cert,
                    "through_proxy": false,
                    "searches": s.searches,
                    "handshakes": s.handshakes,
                    "requests_reaching_site": s.requests,
                    "certificate_validation": setting,
                    "start_per_setting": true,
                });
                let label = format!(
                    "{}; validation `{setting}`: searches answered with the site's 100 items, of {D8V_SEARCHES} {} s apart",
                    case.label,
                    HOST_SPACING.as_secs_f64()
                );
                c.run.value("D", &format!("D8v-{setting}-{}", case.id), &label, "searches", s.answered as f64, extra);
            }
            match run.as_mut() {
                None => run = Some(c.run),
                Some(r) => r.rows.append(&mut c.run.rows),
            }
        }
        runs.extend(run);
    }
    eprintln!("  (D8v, three starts: {:.1} s)", started.elapsed().as_secs_f64());
    runs
}

/// The bench's 30 JSON and 30 HTML indexers with every site over HTTPS (row group `tls`).
const TLS: Profile = Profile {
    json: 30,
    html: 30,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: true,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// The address an indexer's site is reached at (`site_url`): the name its TLS handshakes are
/// logged under, since no server name is sent for an address.
fn site_address(ix: &Indexer) -> String {
    let i: String = ix.site[ix.kind.len()..].chars().take_while(char::is_ascii_digit).collect();
    format!("127.0.{}.{i}", site_net(ix.kind))
}

/// What searches cost these indexers' sites in connections and TLS handshakes since the marks:
/// requests, requests that came on a new connection, whether all came over HTTPS, and the
/// handshakes (full, resumed, failed) with the versions agreed.
fn connection_use(ixs: &[Indexer], hmark: u64, lmark: u64) -> Value {
    let names: std::collections::HashSet<String> = ixs.iter().map(site_address).collect();
    let sites: std::collections::HashSet<&str> = ixs.iter().map(|ix| ix.site.as_str()).collect();
    let hs: Vec<Value> =
        handshakes_since(hmark).into_iter().filter(|h| h["name"].as_str().is_some_and(|n| names.contains(n))).collect();
    let log = mock_log_since(lmark);
    let requests: Vec<&Value> = log.iter().filter(|e| e["site"].as_str().is_some_and(|s| sites.contains(s))).collect();
    let failed = hs.iter().filter(|h| h.get("error").is_some()).count();
    let resumed = hs.iter().filter(|h| h["resumed"] == true).count();
    let mut versions: Vec<&str> = hs.iter().filter_map(|h| h["version"].as_str()).collect();
    versions.sort_unstable();
    versions.dedup();
    json!({
        "requests": requests.len(),
        "new_connections": requests.iter().filter(|e| e["conn_req"] == 0).count(),
        "all_https": requests.iter().all(|e| e["tls"] == true),
        "handshakes": hs.len(),
        "full": hs.len() - resumed - failed,
        "resumed": resumed,
        "failed": failed,
        "versions": versions,
    })
}

/// One unmeasured search per indexer of the kind, each in its turn.
fn warm_up(c: &mut Ctx, kind: &str) {
    for ix in c.of(kind).to_vec() {
        c.wait_turn(&ix);
        let r = c.search(&ix, &token("w"), 30).expect("search");
        assert_eq!(r.status, 200, "warm-up: status {} body {:.200}", r.status, r.body);
    }
}

/// A B row over HTTPS (`overhead` with the per-search probe, so the CPU of one search is exact):
/// with `warm`, one unmeasured search per indexer first (the connections it opened or the
/// sessions it left recorded as `warm_up_connections`). Each row also records the connections and
/// handshakes of its own searches and the system's resident memory after them.
fn tls_overhead(cs: &mut [Ctx], id: &str, label: &str, kind: &str, samples: usize, warm: bool) {
    let warm_use = warm.then(|| {
        let (h, l) = (handshake_mark(), log_mark());
        for c in cs.iter_mut() {
            warm_up(c, kind);
        }
        connection_use(cs[0].of(kind), h, l)
    });
    let (h, l) = (handshake_mark(), log_mark());
    overhead_probed(cs, id, label, kind, samples, true);
    let used = connection_use(cs[0].of(kind), h, l);
    for c in cs.iter_mut() {
        let (rss, _) = rig::memory_kb(c.sut.proc.pid());
        let row = c.run.rows.iter_mut().rev().find(|r| r.id == id).expect("the row just written");
        row.extra["connections"] = used.clone();
        if let Some(w) = &warm_use {
            row.extra["warm_up_connections"] = w.clone();
        }
        row.extra["resident_mb_after"] = json!((rss as f64 / 1024.0 * 10.0).round() / 10.0);
    }
}

/// Every JSON site of the context set to `config` (with its address as `host`, which the mock's
/// TLS settings go by).
fn configure_json_tls(c: &Ctx, config: &Value) {
    for ix in &c.json {
        let mut cfg = config.clone();
        cfg["host"] = json!(site_address(ix));
        configure(ix, cfg);
    }
}

/// Speed over HTTPS (B and C rows): one system started with the
/// bench's 30 JSON and 30 HTML indexers, every site on the mock's TLS listener.
/// - `B1-tls`, `B2-tls`: B1 and B2 over HTTPS after one unmeasured search per indexer, connections
///   kept where the system keeps them.
/// - `B1-tls-resumed`: every answer says `Connection: close`, so each search opens a connection
///   and resumes the TLS session of the last one (if the system offers it).
/// - `B1-tls-full`: the same, the sites resuming no session: a full handshake per search.
///   Against B1-tls the CPU per search of these two is what a resumed and a full handshake cost.
/// - `C1-tls`, `C3-tls`: C1 and C3 over HTTPS on one JSON indexer whose new connections cost
///   150 ms, 10 searches 2.1 s apart.
/// - `C3-tls-idle`: every site searched once, 95 s of nothing, every site again: the second
///   pass's handshakes resumed per 100 (Prowlarr resumes none).
///
/// One system at a time: handshakes are told apart by the sites' addresses only.
fn tls_speed(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    assert_eq!(systems.len(), 1, "the TLS rows measure one system at a time");
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, TLS, b, date)).collect();
    let plain = json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES});
    tls_overhead(
        &mut cs,
        "B1-tls",
        "local overhead per search over HTTPS, JSON definition, 100 rows (46 kB), connections kept",
        "json",
        500,
        true,
    );
    tls_overhead(
        &mut cs,
        "B2-tls",
        "local overhead per search over HTTPS, HTML definition, 100 rows (168 kB), connections kept",
        "html",
        500,
        true,
    );
    configure_json_tls(&cs[0], &json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES, "close": true}));
    tls_overhead(
        &mut cs,
        "B1-tls-resumed",
        "local overhead per search over HTTPS, JSON, 100 rows, the site closing every connection: a new connection and a resumed handshake per search",
        "json",
        300,
        true,
    );
    configure_json_tls(
        &cs[0],
        &json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES, "close": true, "tls_resume": false}),
    );
    tls_overhead(
        &mut cs,
        "B1-tls-full",
        "local overhead per search over HTTPS, JSON, 100 rows, the site closing every connection and resuming no session: a full handshake per search",
        "json",
        300,
        false,
    );
    for c in &cs {
        for ix in &c.json {
            configure(ix, plain.clone());
        }
    }
    const SEARCHES: usize = 10;
    for c in cs.iter_mut() {
        let ix = c.json[0].clone();
        configure(&ix, json!({"total": 100, "conn_setup_ms": 150}));
        let (h, l) = (handshake_mark(), log_mark());
        let mut ms = Vec::with_capacity(SEARCHES);
        for _ in 0..SEARCHES {
            c.wait_turn(&ix);
            let r = c.search(&ix, &token("c"), 30).expect("search");
            assert_eq!((r.status, items(&r.body)), (200, 100), "C3-tls: body {:.200}", r.body);
            ms.push(r.total_ms());
        }
        configure(&ix, plain.clone());
        let used = connection_use(std::slice::from_ref(&ix), h, l);
        let new = used["new_connections"].as_u64().expect("count") as f64;
        c.run.value(
            "C",
            "C1-tls",
            &format!(
                "new upstream connections per 100 searches to one indexer over HTTPS ({SEARCHES} searches 2.1 s apart)"
            ),
            "connections",
            new / SEARCHES as f64 * 100.0,
            used.clone(),
        );
        c.run.dist(
            "C",
            "C3-tls",
            &format!("search latency over HTTPS when a new connection costs 150 ms (searches 1 to {SEARCHES})"),
            "ms",
            &ms,
            json!({"first_search_ms": ms[0], "connections": used}),
        );
    }
    // C3-tls-idle: the first new connection to each site after an idle period, as
    // a schedule or the apps make one, each of the 60 sites asked in turn.
    const IDLE: Duration = Duration::from_secs(95);
    for c in cs.iter_mut() {
        let all: Vec<Indexer> = c.json.iter().chain(&c.html).cloned().collect();
        let pass = |c: &mut Ctx| -> Vec<f64> {
            all.iter()
                .map(|ix| {
                    c.wait_turn(ix);
                    let r = c.search(ix, &token("i"), 30).expect("search");
                    assert_eq!(r.status, 200, "C3-tls-idle: status {} body {:.200}", r.status, r.body);
                    r.total_ms()
                })
                .collect()
        };
        pass(c);
        std::thread::sleep(IDLE);
        let (h, l) = (handshake_mark(), log_mark());
        let ms = pass(c);
        let used = connection_use(&all, h, l);
        let (resumed, handshakes) =
            (used["resumed"].as_u64().expect("count"), used["handshakes"].as_u64().expect("count"));
        let share = if handshakes == 0 { 0.0 } else { resumed as f64 / handshakes as f64 * 100.0 };
        let p50 = {
            let mut s = ms.clone();
            s.sort_by(f64::total_cmp);
            s[s.len() / 2]
        };
        c.run.value("C", "C3-tls-idle", &format!("TLS handshakes resumed per 100 after an idle period: the 60 sites each searched once, nothing for {} s (past dredgr's 90 s idle limit), each searched again", IDLE.as_secs()), "resumed", share, json!({"connections": used, "latency_p50_ms": p50}));
    }
    eprintln!("  (TLS rows with their start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// Row Z's indexers: the bench's 30 JSON and 30 HTML ones over plain HTTP.
const Z: Profile = Profile {
    json: 30,
    html: 30,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// The system's resident memory now and its peak so far (VmHWM), MB to one decimal, into a row's
/// extras.
fn note_memory(c: &mut Ctx, id: &str) {
    let (rss, peak) = rig::memory_kb(c.sut.proc.pid());
    let mb = |kb: u64| (kb as f64 / 102.4).round() / 10.0;
    let row = c.run.rows.iter_mut().rev().find(|r| r.id == id).expect("the row just written");
    row.extra["resident_mb_after"] = json!(mb(rss));
    row.extra["peak_resident_mb_after"] = json!(mb(peak));
}

/// Row Z's codings: the mock's `encoding`, the row id's suffix, how the label names it.
const Z_CODINGS: [(Option<&str>, &str, &str); 3] =
    [(None, "plain", "plain (the control)"), (Some("gzip"), "gz", "gzip"), (Some("br"), "br", "br")];

/// A Z site for its row of `Z_CODINGS`.
fn z_site(ix: &Indexer, row: usize) {
    configure(ix, json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES, "encoding": Z_CODINGS[row].0}));
}

/// What decoding compressed answers costs a search: one system started with the
/// bench's 30 JSON and 30 HTML indexers, each row measured three ways in the same start, the
/// sites' pages plain (the control), gzip (level 6) and br (quality 5, window 22), sent
/// compressed whatever the request asked (the mock's `encoding`):
/// - `B1-plain`, `B1-gz`, `B1-br` and `B2-plain`, `B2-gz`, `B2-br`: B1 and B2 (local overhead,
///   rounds of 30, the per-search probe on: CPU per search exact), the three codings interleaved
///   in every round (`overhead_rows`), after one unmeasured search per indexer.
/// - `D1-z`: D1's fan-out (25 JSON and 25 HTML indexers at 200 ms, ten bursts), the sites plain,
///   gzip and br by turns (place mod 3), so every burst decodes 33 answers at once; overheads and
///   stage medians by coding in `overhead_by_coding`. For memory (a brotli decoder's ring buffer
///   may be up to the stream's window) as much as time.
/// - `G2-z`: the peak resident memory of the start through all of them; every row carries the
///   resident memory after it and the peak so far.
fn compressed_speed(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    assert_eq!(systems.len(), 1, "the compression rows measure one system at a time");
    let started = Instant::now();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, Z, b, date)).collect();
    for (b, kind, what) in [
        ("B1", "json", "JSON definition, 100 rows (46 kB plain)"),
        ("B2", "html", "HTML definition, 100 rows (168 kB plain)"),
    ] {
        for c in cs.iter_mut() {
            warm_up(c, kind);
        }
        let ids: Vec<String> = Z_CODINGS.iter().map(|(_, suffix, _)| format!("{b}-{suffix}")).collect();
        let labels: Vec<String> = Z_CODINGS
            .iter()
            .map(|(_, _, named)| {
                format!("local overhead per search, {what}, pages sent {named}, the three codings interleaved")
            })
            .collect();
        let rows: Vec<(&str, &str)> = ids.iter().zip(&labels).map(|(i, l)| (i.as_str(), l.as_str())).collect();
        overhead_rows(&mut cs, &rows, kind, 500, true, Some(Interleave::Sites(z_site)));
        for c in cs.iter_mut() {
            for id in &ids {
                note_memory(c, id);
            }
        }
        for c in &cs {
            for ix in c.of(kind) {
                configure(ix, json!({"total": 100, "torrent_bytes": H1_TORRENT_BYTES}));
            }
        }
    }
    for c in cs.iter_mut() {
        c.coding_of = Some(|place| Z_CODINGS[place % 3].0);
    }
    fan_out(
        &mut cs,
        "D1-z",
        "fan-out overhead, 50 healthy indexers at 200 ms, the sites' pages plain, gzip and br by turns (place mod 3)",
        mixed,
        flat_200,
        None,
        0,
        10,
    );
    for c in cs.iter_mut() {
        note_memory(c, "D1-z");
    }
    for c in cs.iter_mut() {
        c.coding_of = None;
        let (rss, peak) = rig::memory_kb(c.sut.proc.pid());
        c.run.value(
            "G",
            "G2-z",
            "peak resident memory from start through the compression rows (B1 and B2 plain, gzip and br; D1-z)",
            "MB",
            peak as f64 / 1024.0,
            json!({"resident_at_end_mb": (rss as f64 / 102.4).round() / 10.0}),
        );
    }
    eprintln!("  (compression rows with their start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// Row PX's indexers: 90 of the bench JSON site, three groups of 30 (direct, through the HTTP
/// proxy, through the SOCKS5 proxy), over plain HTTP.
const PX: Profile = Profile {
    json: 90,
    html: 0,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// A route of row PX: the row id's suffix, how the label names it, and the proxy (address, Prowlarr's
/// implementation, dredgr's file `kind`), none for straight to the site.
type PxRoute = (&'static str, &'static str, Option<(&'static str, &'static str, &'static str)>);

/// Row PX's routes, in the order of their groups of `PX`'s indexers: the row id's suffix, how the
/// label names it, the mock proxy (`proxy.rs`: one listener, a proxy per loopback address) and its
/// kind as the system's settings name it (Prowlarr's implementation, dredgr's file `kind`).
const PX_ROUTES: [PxRoute; 3] = [
    ("direct", "straight to the site (the control)", None),
    ("http", "through an HTTP proxy with a user name and password", Some(("127.0.21.41", "Http", "http"))),
    ("socks5", "through a SOCKS5 proxy with a user name and password", Some(("127.0.21.42", "Socks5", "socks5"))),
];

/// The credentials both of row PX's proxies require.
const PX_CREDENTIALS: (&str, &str) = ("pxuser", "pxpass1");

/// The group of 30 a PX indexer belongs to, by its place among the JSON indexers (0-based).
fn px_group(place: usize) -> usize {
    place / (PX.json / PX_ROUTES.len())
}

/// dredgr's file proxies of row PX, each naming the indexers of its group (file ids are the
/// places, from 1).
fn px_dredgr_proxies() -> Value {
    let per = PX.json / PX_ROUTES.len();
    let proxies: Vec<Value> = PX_ROUTES
        .iter()
        .enumerate()
        .filter_map(|(g, (suffix, _, via))| via.map(|(addr, _, kind)| (g, suffix, addr, kind)))
        .map(|(g, suffix, addr, kind)| {
            json!({"id": g, "name": format!("px-{suffix}"), "kind": kind, "host": addr, "port": rig::MOCK_PROXY_PORT,
                "username": PX_CREDENTIALS.0, "password": PX_CREDENTIALS.1, "indexers": (g * per + 1..=(g + 1) * per).collect::<Vec<_>>()})
        })
        .collect();
    json!({"proxies": proxies})
}

/// Prowlarr's proxies of row PX: a tag and a proxy per proxied group (added as a user adds them:
/// Prowlarr tests each through itself first, against the mock's ping page), then each indexer of
/// the group given the tag.
fn px_prowlarr_proxies(c: &Ctx) {
    let ping = json!({"kind": "json", "host": crate::compare_proxy::PING.0, "record": true, "routes": [{"path": crate::compare_proxy::PING.1, "content_type": "application/json", "body": crate::compare_proxy::PING.2}]});
    set_site("ping", ping);
    let schema =
        api(&c.sut, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    for (g, (suffix, _, via)) in PX_ROUTES.iter().enumerate() {
        let Some((addr, implementation, _)) = via else { continue };
        let name = format!("px-{suffix}");
        let r = api(&c.sut, "POST", "/api/v1/tag", Some(&json!({"label": name}).to_string()));
        assert_eq!(r.status, 201, "tag {name}: {} {:.300}", r.status, r.body);
        let tag = r.json()["id"].as_u64().expect("tag id");
        let item = crate::compare_proxy::proxy_item(
            &schema,
            &name,
            implementation,
            addr,
            rig::MOCK_PROXY_PORT,
            PX_CREDENTIALS,
            &[tag],
        );
        let r = api(&c.sut, "POST", "/api/v1/indexerproxy", Some(&item.to_string()));
        assert_eq!(r.status, 201, "proxy {name}: {} {:.400}", r.status, r.body);
        for (_, ix) in c.json.iter().enumerate().filter(|(p, _)| px_group(*p) == g) {
            let mut item = api(&c.sut, "GET", &format!("/api/v1/indexer/{}", ix.id), None).json();
            item["tags"] = json!([tag]);
            let r = api(&c.sut, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", ix.id), Some(&item.to_string()));
            assert_eq!(r.status / 100, 2, "tagging {}: {} {:.300}", ix.site, r.status, r.body);
        }
    }
}

/// The mock proxy log's entries from sequence number `since`.
fn proxy_log_since(since: u64) -> Vec<Value> {
    mock("GET", &format!("/__mock/proxylog?since={since}"), None)
        .json()
        .as_array()
        .cloned()
        .expect("proxy log is an array")
}

fn proxy_mark() -> u64 {
    mock("GET", "/__mock/stats", None).json()["proxy_entries"].as_u64().expect("proxy entries")
}

/// What one PX group's searches cost since the marks: the site requests (all of them carried by
/// the group's route, checked), how many came on a new connection to the site, and the proxy's
/// log entries by kind and outcome (a tunnel per new connection; an HTTP proxy one per request,
/// and one more per 407 asked).
fn px_use(c: &Ctx, group: usize, lmark: u64, pmark: u64) -> Value {
    let sites: std::collections::HashSet<&str> =
        c.json.iter().enumerate().filter(|(p, _)| px_group(*p) == group).map(|(_, ix)| ix.site.as_str()).collect();
    let via = PX_ROUTES[group].2.map(|(addr, _, _)| addr);
    let log = mock_log_since(lmark);
    let requests: Vec<&Value> = log.iter().filter(|e| e["site"].as_str().is_some_and(|s| sites.contains(s))).collect();
    for e in &requests {
        assert_eq!(
            e["via"].as_str(),
            via,
            "{}: a request of group {} not carried as its row says: {e}",
            c.sut.name,
            PX_ROUTES[group].0
        );
    }
    let mut by_outcome: BTreeMap<String, u64> = BTreeMap::new();
    if let Some(addr) = via {
        for p in proxy_log_since(pmark)
            .iter()
            .filter(|p| p["proxy"].as_str().is_some_and(|a| a.split(':').next() == Some(addr)))
        {
            *by_outcome
                .entry(format!("{} {}", p["kind"].as_str().unwrap_or("?"), p["outcome"].as_str().unwrap_or("?")))
                .or_default() += 1;
        }
    }
    json!({
        "requests": requests.len(),
        "new_connections": requests.iter().filter(|e| e["conn_req"] == 0).count(),
        "proxy_entries": by_outcome,
    })
}

/// What a proxy costs a search: one system started with 90 indexers of the bench
/// JSON site over plain HTTP, 30 reached straight, 30 through an HTTP proxy, 30 through a SOCKS5
/// proxy, both proxies the mock's (`proxy.rs`, serving the sites itself: the hop costs the
/// proxy's protocol, not a second connection) and both asking a user name and password:
/// - `B1-px-direct`, `B1-px-http`, `B1-px-socks5`: B1 (local overhead, the site's service time
///   taken off, so the proxy's hop counts as the system's) on each route, the three interleaved
///   in every round (`Interleave::Groups`), after one unmeasured search per indexer; per-search
///   probe on. Each row records its site requests (every one checked to have come by its route),
///   their new connections and the proxy's log by kind and outcome.
fn proxy_speed(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    assert_eq!(systems.len(), 1, "the proxy rows measure one system at a time");
    let started = Instant::now();
    for (_, _, via) in PX_ROUTES {
        if let Some((addr, _, _)) = via {
            let creds = json!({"username": PX_CREDENTIALS.0, "password": PX_CREDENTIALS.1});
            assert_eq!(mock("PUT", &format!("/__mock/proxies/{addr}"), Some(&creds.to_string())).status, 200);
        }
    }
    *DREDGR_SERVICE.lock().expect("service settings lock") = Some(px_dredgr_proxies());
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, PX, b, date)).collect();
    *DREDGR_SERVICE.lock().expect("service settings lock") = None;
    if systems[0].0 == System::Prowlarr {
        px_prowlarr_proxies(&cs[0]);
    }
    let (lmark, pmark) = (log_mark(), proxy_mark());
    for c in cs.iter_mut() {
        warm_up(c, "json");
    }
    let warm: Vec<Value> = (0..PX_ROUTES.len()).map(|g| px_use(&cs[0], g, lmark, pmark)).collect();
    let ids: Vec<String> = PX_ROUTES.iter().map(|(suffix, _, _)| format!("B1-px-{suffix}")).collect();
    let labels: Vec<String> = PX_ROUTES
        .iter()
        .map(|(_, named, _)| {
            format!(
                "local overhead per search, JSON definition, 100 rows (46 kB), {named}, the three routes interleaved"
            )
        })
        .collect();
    let rows: Vec<(&str, &str)> = ids.iter().zip(&labels).map(|(i, l)| (i.as_str(), l.as_str())).collect();
    let (lmark, pmark) = (log_mark(), proxy_mark());
    overhead_rows(&mut cs, &rows, "json", 500, true, Some(Interleave::Groups));
    for c in cs.iter_mut() {
        for (g, id) in ids.iter().enumerate() {
            let used = px_use(c, g, lmark, pmark);
            let row = c.run.rows.iter_mut().rev().find(|r| r.id == *id).expect("the row just written");
            row.extra["connections"] = used;
            row.extra["warm_up_connections"] = warm[g].clone();
        }
        for id in &ids {
            note_memory(c, id);
        }
    }
    eprintln!("  (proxy rows with their start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// D7's indexers: the bench's 30 JSON and 30 HTML ones (B2 in rounds of 30 and D1's 25 + 25, as in
/// the main start), without the failure probes' spares.
const D7: Profile = Profile {
    json: 30,
    html: 30,
    spare: 0,
    spare_kind: "html",
    login: 0,
    default_deadline: false,
    own_definitions: false,
    torznab: 0,
    tls: false,
    dl: 0,
    ptp: 0,
    avistaz: 0,
    torrentday: 0,
    tamilmv: 0,
};

/// D7, the slow machine: each system started again on one core of its own
/// (`rig::OneCore`: the system runs on one core from its first instruction, the bench client and
/// the mock on the others), then B2 and D1 as in the main start, as rows `D7-B2`, `D7-D1` and
/// `D7-D1w`. Each row records the busy time of that core not charged to the system (other
/// processes, interrupts), the system's allowed cores, and for dredgr its runtime's worker
/// threads, which it sizes from the cores it may use.
fn one_core(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let started = Instant::now();
    let pin = rig::OneCore::take();
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, D7, b, date)).collect();
    let mut checks = Vec::new();
    for c in &cs {
        let pid = c.sut.proc.pid();
        let allowed = rig::allowed_cores(pid);
        assert_eq!(allowed, pin.core.to_string(), "{} is not pinned to core {}", c.sut.name, pin.core);
        let mut check = json!({"core": pin.core, "system_cores_allowed": allowed, "client_cores_allowed": rig::allowed_cores(std::process::id()), "mock_cores_allowed": rig::allowed_cores(rig::mock_pid())});
        if c.sut.name == "dredgr" {
            // dredgr names its worker count in its first log line. A build from before that line
            // (an older commit under `cargo xtask ab`) cannot be checked: recorded as null and
            // said, not a stop, so the A/B's other rows still reach the log. A count other than
            // one is always a stop.
            let log = std::fs::read_to_string(rig::run_dir().join(&c.log_name)).unwrap_or_default();
            let workers =
                log.lines().find_map(|l| l.strip_suffix(" worker(s)")?.rsplit(' ').next()?.parse::<usize>().ok());
            match workers {
                Some(1) => {}
                None => eprintln!(
                    "D7: {} does not name its runtime workers (a build before that log line): not checked",
                    c.log_name
                ),
                Some(n) => panic!("dredgr on one core: {n} runtime workers, not 1"),
            }
            check["runtime_workers"] = json!(workers);
        }
        check["system_threads"] = json!(rig::threads(pid));
        checks.push(check);
    }
    // Busy time of the core and the systems' CPU over each scenario: what the core did besides
    // the system (with two systems both are on that core, so both are subtracted).
    let measure = |cs: &mut [Ctx], f: &mut dyn FnMut(&mut [Ctx])| -> f64 {
        let busy = pin.busy_ms();
        let cpu: u64 = cs.iter().map(|c| rig::cpu_us(c.sut.proc.pid())).sum();
        let t = Instant::now();
        f(cs);
        let others_ms = (pin.busy_ms() - busy) as f64
            - (cs.iter().map(|c| rig::cpu_us(c.sut.proc.pid())).sum::<u64>() - cpu) as f64 / 1000.0;
        (others_ms.max(0.0) / (t.elapsed().as_secs_f64() * 1000.0) * 100.0).round() / 100.0
    };
    let b2 = measure(&mut cs, &mut |cs| {
        overhead(cs, "D7-B2", "one core: local overhead per search, HTML definition, 100 rows (168 kB)", "html", 300)
    });
    let d1 = measure(&mut cs, &mut |cs| {
        fan_out(cs, "D7-D1", "one core: fan-out overhead, 50 healthy indexers at 200 ms", mixed, flat_200, None, 0, 10)
    });
    for (c, check) in cs.iter_mut().zip(checks) {
        let n = c.run.rows.len();
        for (row, others) in c.run.rows[n - 3..].iter_mut().zip([b2, d1, d1]) {
            row.extra["one_core"] = check.clone();
            row.extra["one_core"]["core_busy_not_system_cores"] = json!(others);
        }
    }
    drop(pin);
    eprintln!("  (D7 with its start: {:.1} s)", started.elapsed().as_secs_f64());
    cs.into_iter().map(|c| c.run).collect()
}

/// The main runs with the rows of their own starts after their own: D5 (429 sites), D6 (200
/// indexers), D7 (one core) and A2 (500 indexers). Not C2 (login sites): its 100 searches 2.1 s
/// apart take longer than the rest of the bench, for a row about behaviour, not speed
/// (`bench c2`).
fn with_own_starts(mut runs: Vec<Run>, systems: &[(System, Option<&Build>)]) -> Vec<Run> {
    let date = runs[0].date.clone();
    for (run, d5) in runs.iter_mut().zip(retry_burst(systems, &date)) {
        run.rows.extend(d5.rows);
    }
    for (run, d6) in runs.iter_mut().zip(many_indexers(systems, &date)) {
        run.rows.extend(d6.rows);
    }
    for (run, d7) in runs.iter_mut().zip(one_core(systems, &date)) {
        run.rows.extend(d7.rows);
    }
    for (run, a2) in runs.iter_mut().zip(many_at_start(systems, &date)) {
        run.rows.extend(a2.rows);
    }
    runs
}

/// Which scenarios [`run_systems`] runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    All,
    /// The main start's rows through D2, X and D4 and G2, without the restarts (A0, A1, A3) and
    /// the rows of their own starts (`cargo xtask bench d1`: D1 and B1 in their usual places).
    Main,
    /// G1 and the B rows.
    B,
    /// G1 and D1 alone, with two bursts of warm-up and `AB_BURSTS` bursts (default 40), for an
    /// A/B of the fan-out alone (`cargo xtask ab A B d1`).
    D1,
    /// G1, then `AB_ROUNDS` rounds (default 10) of a JSON and an HTML search after
    /// [`QUIET_WAIT`] with nothing asked (`cargo xtask ab A B quiet`: the search after the idle
    /// sweep's trim).
    Quiet,
    /// B3's rows, on their own start (`cargo xtask ab A B b3`): never passed to
    /// [`run_systems`].
    B3,
    /// B6 alone, on its own start (`cargo xtask ab A B b6`): never passed to
    /// [`run_systems`].
    B6,
    /// B7 alone, on its own start (`cargo xtask ab A B b7`): never passed to
    /// [`run_systems`].
    B7,
    /// B8 alone, on its own start (`cargo xtask ab A B b8`): never passed to
    /// [`run_systems`].
    B8,
    /// B9 alone, on its own start (`cargo xtask ab A B b9`): never passed to
    /// [`run_systems`].
    B9,
    /// H1 alone, on its own start with the 30 JSON indexers (`cargo xtask ab A B h1`):
    /// never passed to [`run_systems`].
    H1,
    /// B2 in windows, one start aged first (`cargo xtask ab A B s`): never passed to
    /// [`run_systems`].
    S,
}

/// The quiet spell before each round of `Part::Quiet`: dredgr trims after 90 s without a request,
/// at its next 15 s sweep (`alloc::QUIET_BEFORE_TRIM`), so by 105 s; 5 s of margin.
const QUIET_WAIT: Duration = Duration::from_secs(110);

fn quiet_rounds() -> usize {
    std::env::var("AB_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(10)
}

/// Rows B1-quiet and B2-quiet: each round waits [`QUIET_WAIT`] with nothing asked of either
/// system, then each system in turn (the first rotated per round) is asked one JSON search and,
/// right after, one HTML search, each of an indexer not asked before in the run (no cached
/// connection, as after any quiet spell longer than the pool's 90 s). Local overhead as in B1 and
/// B2, with the probe (CPU, minor faults, wake-ups) around every search. Each system's RssAnon at
/// the end of each quiet spell, before its searches, goes with B1-quiet (`anon_kb`): what
/// the trim left held.
fn after_quiet(cs: &mut [Ctx], rounds: usize) {
    let mark = log_mark();
    let read_probe = |pid: u32| [rig::cpu_us(pid), rig::minor_faults(pid), rig::scheduled_ins(pid)];
    // Per system, per row (JSON, HTML): (token, reply, probe).
    type Sample = (String, Reply, [u64; 3]);
    let mut taken: Vec<[Vec<Sample>; 2]> = cs.iter().map(|_| [Vec::new(), Vec::new()]).collect();
    let mut anon: Vec<Vec<u64>> = cs.iter().map(|_| Vec::new()).collect();
    for round in 0..rounds {
        std::thread::sleep(QUIET_WAIT);
        for (c, anon) in cs.iter().zip(anon.iter_mut()) {
            anon.push(rig::rss_anon_kb(c.sut.proc.pid()));
        }
        for n in turns(cs.len(), round) {
            for (row, kind) in ["json", "html"].into_iter().enumerate() {
                let c = &mut cs[n];
                let ix = c.of(kind)[round % c.of(kind).len()].clone();
                let token = token("q");
                let pid = c.sut.proc.pid();
                let before = read_probe(pid);
                let reply = c.search(&ix, &token, 30).expect("search");
                let after = read_probe(pid);
                assert_eq!(reply.status, 200, "quiet {kind}: status {} body {:.200}", reply.status, reply.body);
                assert_eq!(items(&reply.body), 100, "quiet {kind}: expected 100 items");
                // Freed at once, as in `overhead_rows`.
                let reply = Reply { body: String::new(), ..reply };
                taken[n][row].push((token, reply, [after[0] - before[0], after[1] - before[1], after[2] - before[2]]));
            }
        }
    }
    let log = mock_log_since(mark);
    let rows = [
        ("B1-quiet", "local overhead of the first JSON search after 110 s quiet (100 rows, 46 kB)"),
        ("B2-quiet", "local overhead of an HTML search right after B1-quiet's (100 rows, 168 kB)"),
    ];
    for ((c, taken), anon) in cs.iter_mut().zip(&taken).zip(&anon) {
        for ((id, label), samples) in rows.iter().zip(taken) {
            let splits: Vec<Split> = samples.iter().map(|(t, r, _)| split(r, entry_for(&log, t))).collect();
            let overheads: Vec<f64> = splits.iter().map(|s| s.total - s.upstream).collect();
            let col = |at: usize| percentile(&samples.iter().map(|s| s.2[at] as f64).collect::<Vec<_>>(), 50.0);
            let mut extra = json!({
                "quiet_s": QUIET_WAIT.as_secs(),
                "probe": {"cpu_us_p50": col(0), "minor_faults_p50": col(1), "scheduled_ins_p50": col(2)},
                "minor_faults": samples.iter().map(|s| s.2[1]).collect::<Vec<_>>(),
            });
            if *id == "B1-quiet" {
                extra["anon_kb"] = json!(anon);
            }
            let timings: Vec<Option<&str>> = samples.iter().map(|(_, r, _)| r.header("server-timing")).collect();
            stage_times(&mut extra, &timings, &splits, false);
            c.run.dist("B", id, label, "ms", &overheads, extra);
        }
    }
}

fn d1_bursts() -> usize {
    std::env::var("AB_BURSTS").ok().and_then(|n| n.parse().ok()).unwrap_or(40)
}

/// All scenarios on the given systems, or with `part` G1 and the B rows only (a quick look at
/// the local overhead). The systems share every scenario, alternating within it.
fn run_systems(mut cs: Vec<Ctx>, part: Part) -> Vec<Run> {
    let b_only = part == Part::B;
    let profile = cs[0].profile;
    let configured = profile.json + profile.html + profile.spare;
    let mut lap = Lap(Instant::now());

    let settled = settle_rss(&cs);
    for (c, (rss, after, parts)) in cs.iter_mut().zip(settled) {
        c.run.value(
            "G",
            "G1",
            &format!("resident memory, idle after setup once settled (at most 30 s), {configured} indexers"),
            "MB",
            rss as f64 / 1024.0,
            json!({"settled_after_s": after, "parts_kb": parts}),
        );
    }
    lap.done("G1 (memory settling)");
    if part == Part::D1 {
        for c in cs.iter_mut() {
            caps(c);
        }
        fan_out(
            &mut cs,
            "D1",
            "fan-out overhead, 50 healthy indexers at 200 ms",
            mixed,
            flat_200,
            None,
            2,
            d1_bursts(),
        );
        lap.done("D1");
        return cs.into_iter().map(|c| c.run).collect();
    }
    if part == Part::Quiet {
        for c in cs.iter_mut() {
            caps(c);
        }
        after_quiet(&mut cs, quiet_rounds());
        lap.done("B1-quiet, B2-quiet");
        return cs.into_iter().map(|c| c.run).collect();
    }

    // The failure matrix's long cases wait in the background from here on (see `start_probes`).
    let x_mark = log_mark();
    let mut probes = if b_only { Vec::new() } else { start_probes(&mut cs, true) };
    for c in cs.iter_mut() {
        caps(c);
    }
    lap.done("B4");
    rig_floor(&mut cs[0], 300);
    lap.done("B0");
    overhead(&mut cs, "B1", "local overhead per search, JSON definition, 100 rows (46 kB)", "json", 500);
    lap.done("B1");
    if profile.html > 0 {
        overhead(&mut cs, "B2", "local overhead per search, HTML definition, 100 rows (168 kB)", "html", 500);
        lap.done("B2");
    }
    if b_only {
        return cs.into_iter().map(|c| c.run).collect();
    }
    grabs(&mut cs, H1_ROUNDS);
    lap.done("H1");
    upstream_economy(&mut cs);
    lap.done("C1, C3, F1, C5");
    paging(&mut cs);
    lap.done("F2");
    if profile.html == 0 {
        let n = profile.json;
        fan_out(
            &mut cs,
            "D1j",
            &format!("fan-out overhead, {n} healthy JSON indexers at 200 ms"),
            all_json,
            flat_200,
            None,
            0,
            10,
        );
        fan_out(
            &mut cs,
            "D2j",
            &format!("fan-out overhead of healthy JSON indexers while {} of {n} hang", n.div_ceil(5)),
            all_json,
            flat_200,
            Some(5),
            0,
            3,
        );
    } else {
        fan_out(&mut cs, "D1", "fan-out overhead, 50 healthy indexers at 200 ms", mixed, flat_200, None, 0, 10);
        lap.done("D1");
        fan_out(
            &mut cs,
            "D2",
            "fan-out overhead of healthy indexers while 10 of 50 hang",
            mixed,
            flat_200,
            Some(5),
            0,
            3,
        );
        lap.done("D2");
    }
    probes.extend(start_probes(&mut cs, false));
    finish_probes(&mut cs, probes, x_mark);
    lap.done("X, D4");

    for c in cs.iter_mut() {
        let (rss, peak) = rig::memory_kb(c.sut.proc.pid());
        c.run.value(
            "G",
            "G2",
            "peak resident memory over the whole run",
            "MB",
            peak as f64 / 1024.0,
            json!({"resident_at_end_mb": (rss as f64 / 1024.0).round()}),
        );
    }
    if part == Part::Main {
        return cs.into_iter().map(|c| c.run).collect();
    }

    // The last JSON indexer takes part in no failure scenario. An indexer in back-off answers
    // even t=caps with HTTP 429, which would be measured as a slow start.
    let caps_path = format!("/{}/api?t=caps", cs[0].json[profile.json - 1].id);
    let (mut runs, mut starts, mut logs, mut bins, mut owns) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for c in cs {
        let Ctx { sut, run, restart, log_name, bin, own, listen, .. } = c;
        owns.push((own, listen));
        drop(sut);
        // The startup scenario restarts the system and overwrites its log; keep the run's log,
        // which holds the reason for every failure in the matrix.
        let stem = log_name.trim_end_matches(".log");
        let _ = std::fs::copy(rig::run_dir().join(&log_name), rig::run_dir().join(format!("{stem}-bench.log")));
        runs.push(run);
        starts.push(restart);
        logs.push(log_name);
        bins.push(bin);
    }
    std::thread::sleep(Duration::from_secs(1));
    let mut restarts = restarts_of(&mut runs, &starts, &logs, &owns);
    startup(&mut restarts, configured, &caps_path, 10, A1_ROWS);
    cold_startup(&mut restarts, configured, &caps_path, 10);
    drop(restarts);
    for (run, bin) in runs.iter_mut().zip(bins) {
        match bin {
            None => {
                let install =
                    du_mb(&rig::root().join(format!("vendor/prowlarr/{}/Prowlarr", rig::pin("PROWLARR_VERSION"))));
                run.value("G", "G3", "install size on disk", "MB", install, Value::Null);
            }
            Some(bin) => {
                let stripped = rig::run_dir().join("dredgr.stripped");
                let ok = std::process::Command::new("strip")
                    .arg("-o")
                    .arg(&stripped)
                    .arg(&bin)
                    .status()
                    .is_ok_and(|s| s.success());
                let size =
                    if ok { std::fs::metadata(&stripped).map_or(0.0, |m| m.len() as f64 / 1_048_576.0) } else { -1.0 };
                run.value(
                    "G",
                    "G3",
                    "install size on disk (the stripped release binary)",
                    "MB",
                    (size * 10.0).round() / 10.0,
                    json!({"profile": "release, fat LTO, one codegen unit, debug line tables stripped"}),
                );
            }
        }
    }
    lap.done("A0, A1, A3, G3");
    runs
}

fn du_mb(path: &std::path::Path) -> f64 {
    fn walk(p: &std::path::Path) -> u64 {
        let Ok(meta) = std::fs::symlink_metadata(p) else { return 0 };
        if meta.is_dir() {
            std::fs::read_dir(p).map(|d| d.filter_map(Result::ok).map(|e| walk(&e.path())).sum()).unwrap_or(0)
        } else {
            meta.len()
        }
    }
    (walk(path) as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

/// Today's date in UTC as `YYYY-MM-DD HH:MM`, without a date library.
fn chrono_free_date() -> String {
    let out = std::process::Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `s`: B2's steady state: a start with the 30 HTML indexers, B2 rows of 500
/// searches one after another (`S_WINDOWS`, default 6), so each row's stage medians show where in
/// the start's life the engine stage moves. With two systems (`ab A B s`): `S_AGED` (0 or 1, default
/// 0) first runs `S_AGE` (default 3000) unmeasured HTML searches on that one alone, then the rows
/// alternate between the aged start and the fresh one in the same rounds.
fn steady_only(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let html = Profile { json: 0, html: 30, ..Z };
    let mut cs: Vec<Ctx> = systems.iter().map(|&(s, b)| Ctx::setup(s, html, b, date)).collect();
    for c in cs.iter_mut() {
        warm_up(c, "html");
    }
    if cs.len() == 2 {
        let (aged, n) = (env("S_AGED", 0), env("S_AGE", 3000));
        let c = &mut cs[aged];
        let t = Instant::now();
        for i in 0..n {
            let ix = c.html[i % c.html.len()].clone();
            c.wait_turn(&ix);
            let r = c.search(&ix, &token("a"), 30).expect("search");
            assert_eq!(r.status, 200, "ageing: status {} body {:.200}", r.status, r.body);
        }
        eprintln!(
            "  ({} aged by {n} HTML searches in {:.0} s)",
            if aged == 0 { "A" } else { "B" },
            t.elapsed().as_secs_f64()
        );
    }
    for w in 1..=env("S_WINDOWS", 6) {
        let id = format!("B2-s{w}");
        overhead_probed(
            &mut cs,
            &id,
            &format!("local overhead per search, HTML definition, 100 rows (168 kB), window {w} of 500 searches"),
            "html",
            500,
            true,
        );
        for c in cs.iter_mut() {
            note_memory(c, &id);
        }
    }
    cs.into_iter().map(|c| c.run).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row PX's dredgr side: the file proxies are ones dredgr's configuration takes, and each
    /// carries exactly the indexers of its group (file ids are places from 1), with the
    /// credentials the mock's proxies ask; the direct group is named by none.
    #[test]
    fn px_file_proxies_carry_their_groups() {
        let proxies: Vec<dredgr_server::config::ProxyConfig> =
            serde_json::from_value(px_dredgr_proxies()["proxies"].clone()).expect("proxies dredgr's file takes");
        assert_eq!(proxies.len(), 2);
        for p in &proxies {
            let configured = p.configured();
            let via = configured.via.proxy().expect("a proxy, not a solver");
            let group = PX_ROUTES
                .iter()
                .position(|r| r.2.is_some_and(|(addr, _, _)| addr == via.host))
                .expect("a PX route's proxy");
            assert_eq!(
                (via.port, via.username.as_str(), via.password.as_str()),
                (rig::MOCK_PROXY_PORT, PX_CREDENTIALS.0, PX_CREDENTIALS.1)
            );
            let expected: Vec<u32> =
                (0..PX.json).filter(|&place| px_group(place) == group).map(|place| place as u32 + 1).collect();
            assert_eq!(configured.indexers, expected, "{}", p.name);
            assert_eq!(format!("{:?}", via.kind).to_lowercase(), PX_ROUTES[group].2.expect("proxied").2);
        }
        assert_eq!((px_group(0), px_group(29), px_group(30), px_group(89)), (0, 0, 1, 2));
    }
}
