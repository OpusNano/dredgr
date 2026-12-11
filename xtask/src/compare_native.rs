//! `cargo xt compare native [<tracker>...]`: Prowlarr's native trackers (the
//! indexers it implements in code, not in definitions) recorded against the mock, as golden data
//! for `dredgr-native`.
//!
//! One Prowlarr for every tracker. A tracker's case table is the one stored in its newest golden
//! ([`Phase::groups`]), with the groups its module in `compare_native/*.rs` adds or corrects:
//! groups of steps, each group on its own host (from a hash of its name in `127.11.0.0/16`) and
//! its own indexer, the groups of all trackers at once; inside a group the steps run
//! in order: the site as the mock plays it ([`Step::Site`], the model's answers with `{BASE}` for
//! the group's base URL), the add, searches, caps, grabs, test actions. The site models come from
//! reading Prowlarr's implementation of the tracker (custom-code rule, AGENTS.md) and the
//! tracker's public API documentation where there is any; the check finds where dredgr differs
//! from Prowlarr, not where both misread the site (coverage level `prowlarr-only`).
//!
//! Written per tracker to `verify/golden/<prowlarr>/native/<tracker>.json` (answer bodies and
//! site models in `native/<tracker>/<sha1>`, emptied when the tracker is recorded again), with a
//! digest of its model and table: a tracker whose digest is unchanged is not recorded again
//! (`NATIVE_FRESH=1` records it anyway). Nothing leaves loopback; the run happens inside the rig
//! namespace. A golden stores the table it was recorded from (`cases`, read back by
//! [`stored_groups`]); `--fill-cases` writes the table and site models into goldens of
//! unchanged digest instead, without a run ([`fill_cases`]).
//!
//! The second phase: a tracker's clocked groups ([`Tracker::clocked`]), what
//! follows a failure over time (back-off, `Retry-After`, the next search once it ran out), in a
//! Prowlarr of its own on the stepped clock, moved past its start-up window
//! (15 min) first; one group after another, since [`Step::Past`] moves the one clock. After
//! every step Prowlarr's status of the indexer is kept (`indexer_status`: its back-off in seconds).
//! Written to `native/<tracker>-clock.json` (bodies in `native/<tracker>-clock/`), hosts in
//! `127.12.0.0/16`, a digest of its own.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, mock, mock_log, mock_seq, scrub_key};
use crate::corpus::hex;
use crate::http;
use crate::rig;

mod alpharatio;
mod anidex;
mod anidub;
mod anilibria;
mod animebytes;
mod animez;
mod audiobookbay;
mod avistaz;
mod bakabt;
mod beyondhd;
mod bithdtv;
mod brokenstones;
mod btn;
mod desigaane;
mod dicmusic;
mod dontorrent;
mod family;
mod filelist;
mod gazellegames;
mod greatposterwall;
mod hdbits;
mod hdtorrents;
mod headphones;
mod immortalseed;
mod iptorrents;
mod knaben;
mod libble;
mod lostfilm;
mod mejortorrent;
mod mteamtp;
mod myanonamouse;
mod nebulance;
mod norbits;
mod nzbindex;
mod orpheus;
mod pixelhd;
mod pretome;
mod ptp;
mod redacted;
#[cfg(test)]
pub(crate) mod replay;
mod revolutiontt;
mod rutracker;
mod scenehd;
mod secretcinema;
mod shazbat;
mod simurg;
mod speedapp;
mod speedcd;
mod subsplease;
mod tamilmv;
mod toloka;
mod torrentbytes;
mod torrentday;
mod torrentnetwork;
mod torrentpotato;
mod torrentrss;
mod torrentscsv;
mod torrentsyndikat;
mod uniotaku;
mod xspeeds;

/// Bumped when what a step records or how a group runs changes: every tracker is then recorded
/// again.
const FORMAT: u32 = 2;

pub struct Tracker {
    /// The golden's name and what `compare native <name>` picks (`avistaz`).
    pub name: &'static str,
    /// Prowlarr's schema implementation (`AvistaZ`).
    pub implementation: &'static str,
    /// The tracker's own groups of the first phase: each takes the place of the stored group of
    /// its name or follows them ([`Phase::groups`]); a corrected case starts from a stored group
    /// ([`stored_table`]).
    pub groups: fn() -> Vec<Group>,
    /// The same of the second phase, on the stepped clock; their names start `c-`.
    pub clocked: fn() -> Vec<Group>,
    /// Request headers that are the tracker's protocol beyond those every golden keeps, kept
    /// too (IPTorrents' `cookie` and `user-agent`, both settings).
    pub request_headers: &'static [&'static str],
    /// The name of the schema item to add from where Prowlarr's schema has several of the
    /// implementation (Torrent RSS: `showRSS` and `Torrent RSS Feed`, its default definitions);
    /// none: the first.
    pub preset: Option<&'static str>,
    /// The tracker's API is at another host than its address: `https://api.<the address past
    /// its first dot>` (M-Team's). Its groups' addresses are names
    /// (`https://kp.<group>.<tracker>.test/`, [`site_at`]), the mock site at the API's host,
    /// reached over HTTPS through Prowlarr's global proxy (the mock's HTTP proxy, as `compare
    /// legacy` reaches its hosts); models write the API's address as `{API}`. The replay plays
    /// them at the same names behind a `CONNECT` proxy of its own.
    pub api_host: bool,
}

/// The harness's two phases: the cases at once, and the clocked groups one after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Cases,
    Clocked,
}

impl Phase {
    /// The table recorded against Prowlarr: the one stored in the newest Prowlarr golden
    /// ([`stored_table`]) with the tracker's own groups in it ([`with_own`]).
    pub fn groups(self, t: &Tracker) -> Vec<Group> {
        with_own(stored_table(newest_golden("prowlarr"), &self.stem(t)), self.own(t))
    }

    /// The tracker's own groups of the phase ([`Tracker::groups`]).
    pub fn own(self, t: &Tracker) -> Vec<Group> {
        match self {
            Phase::Cases => (t.groups)(),
            Phase::Clocked => (t.clocked)(),
        }
    }

    /// The golden's stem (`avistaz`, `avistaz-clock`), also its bodies' folder.
    pub fn stem(self, t: &Tracker) -> String {
        match self {
            Phase::Cases => t.name.to_string(),
            Phase::Clocked => format!("{}-clock", t.name),
        }
    }

    fn net(self) -> &'static str {
        match self {
            Phase::Cases => "127.11",
            Phase::Clocked => "127.12",
        }
    }
}

pub const TRACKERS: &[Tracker] = &[
    gazellegames::TRACKER,
    myanonamouse::TRACKER,
    headphones::TRACKER,
    nzbindex::TRACKER,
    shazbat::TRACKER,
    torrentscsv::TRACKER,
    torrentpotato::TRACKER,
    knaben::TRACKER,
    toloka::TRACKER,
    rutracker::TRACKER,
    anidub::TRACKER,
    subsplease::TRACKER,
    anidex::TRACKER,
    bakabt::TRACKER,
    avistaz::TRACKER,
    family::CINEMAZ,
    family::PRIVATEHD,
    family::EXOTICAZ,
    animez::TRACKER,
    ptp::TRACKER,
    btn::TRACKER,
    hdbits::TRACKER,
    beyondhd::TRACKER,
    filelist::TRACKER,
    iptorrents::TRACKER,
    torrentday::TRACKER,
    animebytes::TRACKER,
    torrentrss::TRACKER,
    nebulance::TRACKER,
    mteamtp::TRACKER,
    greatposterwall::TRACKER,
    redacted::TRACKER,
    orpheus::TRACKER,
    secretcinema::TRACKER,
    dicmusic::TRACKER,
    brokenstones::TRACKER,
    desigaane::TRACKER,
    libble::TRACKER,
    hdtorrents::TRACKER,
    speedcd::TRACKER,
    xspeeds::TRACKER,
    bithdtv::TRACKER,
    torrentbytes::TRACKER,
    revolutiontt::TRACKER,
    pixelhd::TRACKER,
    scenehd::TRACKER,
    speedapp::TRACKER,
    speedapp::RETROFLIX,
    norbits::TRACKER,
    alpharatio::TRACKER,
    immortalseed::TRACKER,
    pretome::TRACKER,
    torrentsyndikat::TRACKER,
    uniotaku::TRACKER,
];

/// Trackers recorded whose dredgr side is not built yet: `compare native` records them with the
/// others; they move to [`TRACKERS`] (replayed, their settings checked) once `dredgr-native`
/// has them.
pub const RECORDED_ONLY: &[Tracker] = &[];

/// Trackers Prowlarr lacks: their model and case table, recorded and replayed against Jackett
/// only (`compare jackett`, [`crate::compare_jackett::REFERENCES`]), never against Prowlarr.
pub const JACKETT_ONLY: &[Tracker] = &[
    simurg::TRACKER,
    torrentnetwork::TRACKER,
    anilibria::TRACKER,
    audiobookbay::TRACKER,
    mejortorrent::TRACKER,
    dontorrent::TRACKER,
    lostfilm::TRACKER,
    tamilmv::TRACKER,
];

/// Trackers whose API is at one fixed name whatever address the indexer is added at (Knaben's
/// `https://api.knaben.org/v1`): the tracker, the API's host, the base URL its groups are
/// added at. Every group reaches the same name through the mock's proxy, so the groups run one
/// after another, each group's site removed when it ends ([`Tracker::api_host`] is set too).
pub const FIXED_API: &[(&str, &str, &str)] = &[("knaben", "api.knaben.org", "https://knaben.org/")];

pub fn fixed_api(tracker: &str) -> Option<&'static str> {
    FIXED_API.iter().find(|f| f.0 == tracker).map(|f| f.1)
}

fn recorded() -> impl Iterator<Item = &'static Tracker> {
    TRACKERS.iter().chain(RECORDED_ONLY)
}

/// The schema item of a tracker's implementation (its preset where it has several).
fn schema_item<'a>(schema: &'a [Value], t: &Tracker) -> &'a Value {
    let mut of = schema.iter().filter(|i| i["implementation"] == t.implementation).peekable();
    let first = of.peek().copied().unwrap_or_else(|| panic!("no {} in Prowlarr's schema", t.implementation));
    match t.preset {
        Some(name) => {
            schema.iter().find(|i| i["implementation"] == t.implementation && i["name"] == name).unwrap_or_else(|| {
                panic!("no {} named {name} in Prowlarr's schema (the first: {})", t.implementation, first["name"])
            })
        }
        None => first,
    }
}

/// A group of steps on one host and one indexer, run in order.
#[derive(Serialize)]
pub struct Group {
    pub name: &'static str,
    /// Schema fields set on the add beyond `baseUrl` (which is the group's).
    pub settings: Vec<(&'static str, Value)>,
    pub steps: Vec<Step>,
}

#[derive(Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// The site as the mock plays it from here on: a mock site (`routes`, `session`, ...) whose
    /// text has `{BASE}` for the group's base URL (with its trailing slash).
    Site { site: Value },
    /// The indexer added as a user adds it (Prowlarr tests it first), or with `force` saved
    /// without the test.
    Add { force: bool },
    /// The add once more after a refused one (a corrected site), as a user tries again.
    Retry,
    /// The add with `forceSave` when the add before was refused, as a user saves an indexer
    /// whose test failed; nothing when it was saved. Steps after a forced add that was refused
    /// too are kept as skipped (Torrent RSS: Prowlarr refuses saving a feed it cannot read).
    ForceIfRefused,
    /// The indexer's test action on its stored settings (`POST /api/v1/indexer/test`).
    Test,
    /// A Torznab request to the indexer's feed (`extended=1` added).
    Search { case: &'static str, params: Vec<(&'static str, &'static str)> },
    /// The indexer's caps document.
    Caps,
    /// What Prowlarr keeps of the indexer's session in its database: the stored
    /// settings' `token` (AvistaZ's family writes its login's token there) and the indexer's
    /// `IndexerStatus` row's `Cookies` and `CookiesExpirationDate` (where definitions keep theirs).
    Stored,
    /// The `item`th release of the last feed fetched through its download link.
    Grab { item: usize },
    /// The stepped clock moved 3 s past the end of the indexer's back-off, if it is in one
    /// (clocked groups only).
    Past,
}

/// The settle after a step before its requests are read from the mock's log: Prowlarr answers
/// before some of its own writes (status, back-off) are done.
pub(crate) const SETTLE: Duration = Duration::from_millis(300);

/// The digest of a tracker's model and table of one phase: what is sent to Prowlarr and the
/// mock, with the harness's format and the pinned Prowlarr.
pub fn digest(t: &Tracker, phase: Phase) -> String {
    digest_of(t, phase, &phase.groups(t))
}

/// [`digest`] of the table `groups` (a golden's stored one, [`stored_groups`]).
pub fn digest_of(t: &Tracker, phase: Phase, groups: &[Group]) -> String {
    let mut doc = json!({"format": FORMAT, "prowlarr": rig::pin("PROWLARR_VERSION"), "name": t.name, "implementation": t.implementation, "groups": groups});
    if phase == Phase::Clocked {
        doc["phase"] = json!({"clocked": CLOCK_FORMAT});
    }
    if let Some(preset) = t.preset {
        doc["preset"] = json!(preset);
    }
    if t.api_host {
        doc["api_host"] = json!(true);
    }
    hex(&dredgr_engine::sha1::sha1(doc.to_string().as_bytes()))
}

/// Bumped when what a clocked step records or how the clocked phase runs changes.
const CLOCK_FORMAT: u32 = 1;

/// Each group's host: a hash of `<tracker>/<group>` in the phase's network; for a tracker
/// whose API is at another host ([`Tracker::api_host`]), that host's name.
pub fn hosts(tables: &[(&Tracker, Vec<Group>)], phase: Phase) -> BTreeMap<String, String> {
    let (named, numbered): (Vec<_>, Vec<_>) = tables.iter().partition(|(t, _)| t.api_host);
    let names: Vec<String> =
        numbered.iter().flat_map(|(t, gs)| gs.iter().map(move |g| format!("{}/{}", t.name, g.name))).collect();
    let mut hosts = crate::corpus::hosts_in(phase.net(), names.iter().map(String::as_str));
    for (t, gs) in named {
        for g in gs {
            hosts.insert(
                format!("{}/{}", t.name, g.name),
                fixed_api(t.name).map_or_else(|| format!("api.{}.{}.test", g.name, t.name), str::to_string),
            );
        }
    }
    hosts
}

/// A group's base URL (what the indexer is added at) from its host: `http://<host>:<port>/`,
/// or for a tracker whose API is at another host, `https://kp.<the API host past api.>/`.
pub fn site_at(t: &Tracker, host: &str) -> String {
    if let Some(f) = FIXED_API.iter().find(|f| f.1 == host) {
        return f.2.to_string();
    }
    if t.api_host {
        let rest = host.strip_prefix("api.").expect("an API host's name starts api.");
        format!("https://kp.{rest}/")
    } else {
        format!("http://{host}:{}/", rig::MOCK_PORT)
    }
}

/// The API's address of a tracker at `base` whose API is at another host ([`Tracker::api_host`]):
/// `https://api.` and the base URL past its first dot (M-Team's rule, the port and path kept).
pub fn api_of(base: &str) -> String {
    if let Some(f) = FIXED_API.iter().find(|f| f.2 == base) {
        return format!("https://{}/", f.1);
    }
    format!("https://api.{}", base.split_once('.').map_or("", |(_, rest)| rest))
}

/// A model's text with the group's base URL in place of `{BASE}`, of `{SBASE}` the same
/// URL with `https` (a link the site gives in another scheme than it is asked in: BTN's), and
/// of `{API}` the API's address at another host ([`api_of`]).
pub fn with_base(model: &str, base: &str) -> String {
    model
        .replace("{SBASE}", &base.replacen("http://", "https://", 1))
        .replace("{API}", &api_of(base))
        .replace("{BASE}", base)
}

pub(crate) fn site_name(tracker: &str, group: &str) -> String {
    format!("nt-{tracker}-{group}")
}

/// A body kept in the tracker's folder (`<tracker>/<sha1>`); the document keeps that path,
/// relative to `native/`.
pub(crate) fn keep(bodies: &Path, bytes: &[u8]) -> String {
    let name = hex(&dredgr_engine::sha1::sha1(bytes));
    let path = bodies.join(&name);
    if !path.exists() {
        std::fs::write(&path, bytes).expect("write body");
    }
    let folder = bodies.file_name().and_then(|f| f.to_str()).expect("the tracker's folder");
    format!("{folder}/{name}")
}

/// A site step as the golden keeps it: the model, its text before [`with_base`], kept as a
/// body in the tracker's folder ([`keep`]) and named by the step's `site`.
pub(crate) fn site_step(bodies: &Path, model: &Value) -> Value {
    json!({"step": "site", "site": keep(bodies, model.to_string().as_bytes())})
}

/// A case table as its golden stores it (`cases`): the groups as they serialize, each site
/// model kept as a body ([`site_step`]).
pub(crate) fn cases_doc(groups: &[impl Serialize], bodies: &Path) -> Value {
    let mut cases = serde_json::to_value(groups).expect("a table serializes");
    for g in cases.as_array_mut().expect("groups") {
        for s in g["steps"].as_array_mut().expect("steps").iter_mut().filter(|s| s["step"] == "site") {
            *s = site_step(bodies, &s["site"]);
        }
    }
    cases
}

/// The case table stored in the golden `<dir>/<stem>.json` ([`cases_doc`]), its site models
/// read from their files: the table it was recorded from, as its builder gave it.
///
/// The table's texts are leaked: a [`Group`]'s are `'static`, and a process reads each
/// golden's table once.
///
/// # Panics
/// When the golden or a model is missing, or its `cases` is not a table.
pub fn stored_groups(dir: &Path, stem: &str) -> Vec<Group> {
    let path = dir.join(format!("{stem}.json"));
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
            .expect("golden JSON");
    let leak = |v: &Value| -> &'static str { Box::leak(v.as_str().expect("a table's text").into()) };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_else(|| panic!("{stem}: not a list: {v}"));
    let step = |s: &Value| match s["step"].as_str().unwrap_or("") {
        "site" => {
            let file = dir.join(s["site"].as_str().expect("the model's file"));
            Step::Site { site: serde_json::from_slice(&std::fs::read(&file).expect("site model")).expect("model JSON") }
        }
        "add" => Step::Add { force: s["force"].as_bool().expect("force") },
        "retry" => Step::Retry,
        "force_if_refused" => Step::ForceIfRefused,
        "test" => Step::Test,
        "search" => Step::Search {
            case: leak(&s["case"]),
            params: list(&s["params"]).iter().map(|kv| (leak(&kv[0]), leak(&kv[1]))).collect(),
        },
        "caps" => Step::Caps,
        "stored" => Step::Stored,
        "grab" => Step::Grab { item: s["item"].as_u64().expect("item") as usize },
        "past" => Step::Past,
        other => panic!("{stem}: a stored step {other:?}"),
    };
    list(&doc["cases"])
        .iter()
        .map(|g| Group {
            name: leak(&g["name"]),
            settings: list(&g["settings"]).iter().map(|kv| (leak(&kv[0]), kv[1].clone())).collect(),
            steps: list(&g["steps"]).iter().map(step).collect(),
        })
        .collect()
}

/// Fills the golden `<dir>/<stem>.json` recorded from the case table `groups` without
/// recording again: each site step becomes [`site_step`] and the table is stored
/// ([`cases_doc`]); nothing else in it changes.
///
/// # Panics
/// When the golden's digest is not `digest` (its table changed since: it is recorded again
/// instead), or its groups are not the table's.
pub(crate) fn fill_cases(dir: &Path, stem: &str, digest: &str, groups: &[Group]) {
    let path = dir.join(format!("{stem}.json"));
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).expect("golden JSON");
    assert_eq!(doc["digest"], digest, "{stem}: the golden is of another table: record it again");
    let bodies = dir.join(stem);
    std::fs::create_dir_all(&bodies).expect("bodies dir");
    let recs = doc["groups"].as_array_mut().expect("groups");
    for g in groups {
        let rec =
            recs.iter_mut().find(|r| r["name"] == g.name).unwrap_or_else(|| panic!("{stem}: no group {}", g.name));
        let steps = rec["steps"].as_array_mut().expect("steps");
        assert_eq!(steps.len(), g.steps.len(), "{stem}/{}: the golden's steps are not the table's", g.name);
        for (step, s) in g.steps.iter().zip(steps) {
            if let Step::Site { site: model } = step {
                assert_eq!(s["step"], "site", "{stem}/{}: a site step recorded as {}", g.name, s["step"]);
                *s = site_step(&bodies, model);
            }
        }
    }
    doc["cases"] = cases_doc(groups, &bodies);
    std::fs::write(&path, serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
}

/// The bytes of a logged body (`body` or `resp_body`, one character a byte when flagged).
fn logged_bytes(entry: &Value, key: &str) -> Vec<u8> {
    let text = entry[key].as_str().unwrap_or("");
    if entry[format!("{key}_latin1")] == true {
        text.chars().map(|c| c as u32 as u8).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

/// The requests the site got, as the golden keeps them: method, path and query, the headers
/// that are the tracker's protocol (not `host`, `traceparent`, the agent or the connection's,
/// unless the tracker names them in `kept`), the request body, and the answer the mock gave.
pub(crate) fn upstream(log: &[Value], bodies: &Path, kept: &[&str]) -> Vec<Value> {
    log.iter()
        .map(|e| {
            let dropped = |k: &str| matches!(k, "traceparent" | "user-agent" | "host" | "connection" | "content-length" | "accept-encoding") && !kept.contains(&k);
            let headers: Vec<Value> = e["headers"].as_array().map(|h| h.iter().filter(|kv| !kv[0].as_str().is_some_and(dropped)).cloned().collect()).unwrap_or_default();
            let content_type = e["resp_headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0] == "content-type")).map(|kv| kv[1].clone()).unwrap_or(Value::Null);
            let sent = logged_bytes(e, "body");
            json!({
                "method": e["method"], "uri": e["uri"], "headers": headers,
                "body": if sent.is_empty() { Value::Null } else { json!(String::from_utf8_lossy(&sent)) },
                "status": e["status"], "content_type": content_type,
                "response_headers": e["resp_headers"].as_array().map(|h| h.iter().filter(|kv| kv[0] == "retry-after").cloned().collect::<Vec<_>>()).unwrap_or_default(),
                "body_file": keep(bodies, &logged_bytes(e, "resp_body")),
            })
        })
        .collect()
}

/// The public application keys trackers' protocols send in their requests (Headphones VIP's,
/// not a user's: the same for every user), as the goldens write them: by name, so the
/// pre-push check's rule for 32-digit API keys holds. The replay names dredgr's the
/// same way.
pub(crate) const APP_KEYS: &[(&str, &str)] = &[("{HEADPHONES_APP_KEY}", headphones::APP_KEY)];

pub(crate) fn named_app_keys(text: &str) -> std::borrow::Cow<'_, str> {
    let mut out = std::borrow::Cow::Borrowed(text);
    for (name, key) in APP_KEYS {
        if out.contains(key) {
            out = std::borrow::Cow::Owned(out.replace(key, name));
        }
    }
    out
}

/// A step's record with every public application key named (its requests' URIs, and whatever
/// Prowlarr wrote of it).
fn scrub_app_keys(rec: &mut Value) {
    let text = rec.to_string();
    if let std::borrow::Cow::Owned(named) = named_app_keys(&text) {
        *rec = serde_json::from_str(&named).expect("a key named in JSON is JSON");
    }
}

/// A validation or error answer of Prowlarr's API as the golden keeps it.
fn errors(body: &str) -> Value {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(a)) => Value::Array(
            a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]})).collect(),
        ),
        Ok(v) => v.get("message").cloned().unwrap_or(v),
        Err(_) => json!(body),
    }
}

/// The add's body: the schema item with the group's name, base URL and settings.
///
/// A setting's text may hold `{BASE}` (Torrent RSS: the feed's full URL is its `baseUrl`).
fn item_for(schema: &Value, group: &Group, name: &str, base: &str) -> Value {
    let mut item = schema.clone();
    item["name"] = json!(name);
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    for f in item["fields"].as_array_mut().expect("fields") {
        let key = f["name"].as_str().unwrap_or("").to_string();
        if key == "baseUrl" {
            f["value"] = json!(base);
        }
        if let Some((_, v)) = group.settings.iter().find(|(k, _)| *k == key) {
            f["value"] = serde_json::from_str(&with_base(&v.to_string(), base)).expect("a setting's JSON");
        }
    }
    for (k, _) in &group.settings {
        assert!(
            item["fields"].as_array().expect("fields").iter().any(|f| f["name"] == *k),
            "{}: no field {k} in Prowlarr's schema (its fields: {})",
            group.name,
            item["fields"]
                .as_array()
                .expect("fields")
                .iter()
                .filter_map(|f| f["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    item
}

/// The download links of a feed's items, in order.
pub(crate) fn links(feed: &str) -> Vec<String> {
    feed.split("<item>")
        .skip(1)
        .filter_map(|c| c.split("<link>").nth(1)?.split("</link>").next().map(|l| l.replace("&amp;", "&")))
        .collect()
}

/// Prowlarr's status of indexer `id` as a clocked step keeps it: whether it is in back-off now
/// (`disabled`), and the back-off it set at its last failure in seconds (`backoff_s`, its
/// `disabledTill` less its `mostRecentFailure`), with the times as Prowlarr wrote them.
fn status(key: &str, id: u64, clock: &rig::Clock) -> Value {
    use crate::compare_ladder::{status_of, unix};
    let s = status_of(key, id);
    let till = s["disabledTill"].as_str().and_then(unix);
    let failed = s["mostRecentFailure"].as_str().and_then(unix);
    json!({
        "disabled": till.is_some_and(|t| t > clock.now()),
        "backoff_s": till.zip(failed).map(|(t, f)| t - f),
        "disabledTill": s["disabledTill"], "mostRecentFailure": s["mostRecentFailure"], "initialFailure": s["initialFailure"],
    })
}

/// The settle after a clocked step before Prowlarr's status is read (as `compare ladder`'s).
const CLOCK_SETTLE: Duration = Duration::from_millis(1500);

/// One group's steps against Prowlarr, recorded; on the stepped `clock` in the second phase.
#[allow(
    clippy::too_many_arguments,
    reason = "a group's run needs the phase's Prowlarr, schema, host, folders and clock"
)]
fn record_group(
    key: &str,
    schema: &Value,
    t: &Tracker,
    group: &Group,
    host: &str,
    bodies: &Path,
    db: &Path,
    clock: Option<&rig::Clock>,
) -> Value {
    let tracker = t.name;
    let site = site_name(tracker, group.name);
    let base = site_at(t, host);
    let name = format!("{tracker}-{}", group.name);
    let item = item_for(schema, group, &name, &base);
    let mut id: Option<u64> = None;
    let mut forced_add_refused = false;
    let mut last_feed = String::new();
    let mut steps = Vec::new();
    for step in &group.steps {
        let seq = mock_seq();
        let started = Instant::now();
        let mut rec = match step {
            Step::Site { site: model } => {
                let mut cfg: Value = serde_json::from_str(&with_base(&model.to_string(), &base)).expect("site JSON");
                cfg["host"] = json!(host);
                cfg["record"] = json!(true);
                let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&cfg.to_string()));
                assert_eq!(r.status, 200, "mock refused the site of {name}: {}", r.body);
                steps.push(site_step(bodies, model));
                continue;
            }
            Step::ForceIfRefused if id.is_some() => {
                steps.push(json!({"step": "force", "skipped": true}));
                continue;
            }
            Step::Search { .. } | Step::Test | Step::Caps | Step::Grab { .. } | Step::Past | Step::Stored
                if id.is_none() && forced_add_refused =>
            {
                steps.push(json!({"step": match step { Step::Search { .. } => "search", Step::Test => "test", Step::Caps => "caps", Step::Grab { .. } => "grab", Step::Stored => "stored", _ => "past" }, "case": match step { Step::Search { case, .. } => json!(case), _ => Value::Null }, "skipped": true}));
                continue;
            }
            Step::Add { .. } | Step::Retry | Step::ForceIfRefused if matches!(step, Step::Retry) || id.is_none() => {
                let force = matches!(step, Step::Add { force: true } | Step::ForceIfRefused);
                let path = if force { "/api/v1/indexer?forceSave=true" } else { "/api/v1/indexer" };
                let r = api(key, "POST", path, Some(&item.to_string()));
                let mut rec = json!({"step": match step { Step::Retry => "retry", Step::ForceIfRefused => "force", _ => "add" }, "force": force, "status": r.status});
                if r.status == 201 {
                    let v = r.json();
                    id = v["id"].as_u64();
                    rec["indexer_id"] = json!(id);
                    rec["stored"] = json!({"protocol": v["protocol"], "privacy": v["privacy"], "supportsRss": v["supportsRss"], "supportsSearch": v["supportsSearch"], "supportsRedirect": v["supportsRedirect"], "supportsPagination": v["supportsPagination"], "capabilities": v["capabilities"],
                        "fields": v["fields"].as_array().expect("fields").iter().map(|f| json!([f["name"], f.get("value").cloned().unwrap_or(Value::Null)])).collect::<Vec<_>>()});
                } else {
                    forced_add_refused |= force;
                    rec["errors"] = errors(&r.body);
                    eprintln!("{name}: add refused ({}): {}", r.status, rec["errors"]);
                }
                rec
            }
            Step::Add { .. } | Step::Retry | Step::ForceIfRefused => panic!("{name}: added twice"),
            Step::Test => {
                let id = id.unwrap_or_else(|| panic!("{name}: a test before the add"));
                let stored = api(key, "GET", &format!("/api/v1/indexer/{id}"), None);
                let r = api(key, "POST", "/api/v1/indexer/test", Some(&stored.body));
                json!({"step": "test", "status": r.status, "errors": if r.status == 200 { Value::Null } else { errors(&r.body) }})
            }
            Step::Search { case, params } => {
                let id = id.unwrap_or_else(|| panic!("{name}: a search before the add"));
                let query = format!("/{id}/api?{}&extended=1&apikey={{APIKEY}}", encode(params));
                // When it was asked, by Prowlarr's clock: a site's relative dates (IPTorrents'
                // `2 hours ago`) are read against it.
                let at = clock.map_or_else(
                    || {
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs() as i64)
                    },
                    rig::Clock::now,
                );
                let reply = http::get(&rig::prowlarr_url(&query.replace("{APIKEY}", key)), 120)
                    .unwrap_or_else(|e| panic!("{case} on {name}: {e}"));
                let body = scrub_key(&reply.body, key);
                if reply.status == 200 {
                    last_feed.clone_from(&body);
                }
                json!({"step": "search", "case": case, "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "query": query, "at": at,
                    "status": reply.status, "headers": kept_headers(&reply),
                    // A feed as its items (every value and the order; Prowlarr's links change
                    // with every answer); anything else as its text.
                    "items": if reply.status == 200 { json!(feed_items(&reply.body)) } else { Value::Null },
                    "body": if reply.status == 200 { Value::Null } else { json!(body) }})
            }
            Step::Caps => {
                let id = id.unwrap_or_else(|| panic!("{name}: caps before the add"));
                let reply = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={key}")), 30)
                    .unwrap_or_else(|e| panic!("caps of {name}: {e}"));
                json!({"step": "caps", "status": reply.status, "headers": kept_headers(&reply), "body": scrub_key(&reply.body, key)})
            }
            Step::Grab { item: n } => {
                let links = links(&last_feed);
                let Some(link) = links.get(*n) else {
                    steps.push(json!({"step": "grab", "item": n, "missing": true}));
                    continue;
                };
                let url = link.replace("{APIKEY}", key);
                // A link Prowlarr's server does not serve (empty, a magnet): kept as written.
                let Some(path) =
                    url.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, p)| format!("/{p}"))
                else {
                    steps.push(json!({"step": "grab", "item": n, "link": link}));
                    continue;
                };
                let (reply, bytes) = http::get_bytes(&rig::prowlarr_url(&path), 60)
                    .unwrap_or_else(|e| panic!("grab {n} on {name}: {e}"));
                json!({"step": "grab", "item": n, "status": reply.status, "headers": kept_headers(&reply), "body_file": keep(bodies, &bytes)})
            }
            Step::Stored => {
                let id = id.unwrap_or_else(|| panic!("{name}: stored before the add"));
                json!({"step": "stored", "kept": kept_session(db, id)})
            }
            Step::Past => {
                let id = id.unwrap_or_else(|| panic!("{name}: past a back-off before the add"));
                let clock = clock.unwrap_or_else(|| panic!("{name}: Past outside the clocked phase"));
                let s = status(key, id, clock);
                let till =
                    s["disabledTill"].as_str().and_then(crate::compare_ladder::unix).filter(|_| s["disabled"] == true);
                if let Some(t) = till {
                    clock.advance_to(t + 3);
                }
                json!({"step": "past", "moved": till.is_some()})
            }
        };
        std::thread::sleep(SETTLE);
        rec["ms"] = json!(started.elapsed().as_millis() as u64);
        rec["upstream"] = json!(upstream(&mock_log(&site, seq), bodies, t.request_headers));
        scrub_app_keys(&mut rec);
        if let (Some(clock), Some(id)) = (clock, id) {
            std::thread::sleep(CLOCK_SETTLE);
            rec["indexer_status"] = status(key, id, clock);
        }
        steps.push(rec);
    }
    if fixed_api(tracker).is_some() {
        let r = mock("DELETE", &format!("/__mock/sites/{site}"), None);
        assert_eq!(r.status, 200, "mock kept the site of {name}: {}", r.body);
    }
    json!({"name": group.name, "host": host, "base": base, "settings": group.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "steps": steps})
}

/// The newest golden folder of `tool` (`prowlarr`, `jackett`) by version,
/// `verify/golden/<tool>-<version>/native`: the pinned one, or the one a new pin's recording
/// starts from.
pub fn newest_golden(tool: &str) -> Option<std::path::PathBuf> {
    let root = rig::root().join("verify/golden");
    let version = |name: &str| -> Option<Vec<u64>> {
        name.strip_prefix(tool)?.strip_prefix('-')?.split('.').map(|n| n.parse().ok()).collect()
    };
    std::fs::read_dir(&root)
        .ok()?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| Some((version(&name)?, root.join(name).join("native"))))
        .max()
        .map(|(_, dir)| dir)
}

/// The table stored in `<dir>/<stem>.json` ([`stored_groups`]); none without the golden.
pub fn stored_table(dir: Option<std::path::PathBuf>, stem: &str) -> Vec<Group> {
    match dir {
        Some(dir) if dir.join(format!("{stem}.json")).exists() => stored_groups(&dir, stem),
        _ => Vec::new(),
    }
}

/// The table `stored` with each of `own` in place of the group of its name, or after them.
pub fn with_own(mut stored: Vec<Group>, own: Vec<Group>) -> Vec<Group> {
    for g in own {
        match stored.iter_mut().find(|s| s.name == g.name) {
            Some(s) => *s = g,
            None => stored.push(g),
        }
    }
    stored
}

/// The pinned Prowlarr's native goldens: `verify/golden/prowlarr-<version>/native`.
pub fn golden_dir() -> std::path::PathBuf {
    rig::root().join(format!("verify/golden/prowlarr-{}/native", rig::pin("PROWLARR_VERSION")))
}

pub fn run() -> bool {
    let mut asked: Vec<String> = std::env::args().skip(3).collect();
    let fill = asked.first().is_some_and(|a| a == "--fill-cases");
    if fill {
        asked.remove(0);
    }
    let fresh = std::env::var_os("NATIVE_FRESH").is_some_and(|v| v == "1");
    let version = rig::pin("PROWLARR_VERSION");
    let dir = golden_dir();
    for a in &asked {
        assert!(
            recorded().any(|t| t.name == a),
            "no tracker {a} (known: {})",
            recorded().map(|t| t.name).collect::<Vec<_>>().join(", ")
        );
    }
    if fill {
        for t in recorded().filter(|t| asked.is_empty() || asked.iter().any(|a| a == t.name)) {
            for phase in [Phase::Cases, Phase::Clocked] {
                let groups = phase.groups(t);
                if !groups.is_empty() {
                    fill_cases(&dir, &phase.stem(t), &digest(t, phase), &groups);
                }
            }
        }
        return true;
    }
    rig::ensure_contained();
    std::fs::create_dir_all(&dir).expect("golden dir");
    let due = |phase: Phase| -> Vec<&Tracker> {
        recorded()
            .filter(|t| asked.is_empty() || asked.iter().any(|a| a == t.name))
            .filter(|t| !phase.groups(t).is_empty())
            .filter(|t| {
                let kept = std::fs::read_to_string(dir.join(format!("{}.json", phase.stem(t))))
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok());
                let same = kept.is_some_and(|k| k["digest"] == digest(t, phase).as_str());
                if same && !fresh {
                    println!("{}: unchanged (digest), not recorded again", phase.stem(t));
                }
                fresh || !same
            })
            .collect()
    };
    let (cases, clocked) = (due(Phase::Cases), due(Phase::Clocked));
    if cases.is_empty() && clocked.is_empty() {
        return true;
    }
    let _mock = rig::start_mock();
    for (phase, due) in [(Phase::Cases, cases), (Phase::Clocked, clocked)] {
        if !due.is_empty() {
            record_phase(phase, &due, &dir, &version);
        }
    }
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// The names Prowlarr stores a tracker's settings under (the `Settings` of its indexers in
/// `prowlarr.db`, as a backup holds them): what the importer reads, which is not always
/// the schema's field name (PassThePopcorn's `apiUser` is `aPIUser` in the schema). Every
/// indexer's names, the first's order first: an unset optional setting is not stored (Shazbat's
/// `showPagesFetchLimit`), and which group's indexer is first is a race.
fn stored_settings(data: &Path, implementation: &str) -> Value {
    let db = dredgr_server::store::rusqlite::Connection::open_with_flags(
        data.join("prowlarr.db"),
        dredgr_server::store::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("Prowlarr's database");
    let mut rows =
        db.prepare("SELECT Settings FROM Indexers WHERE Implementation = ?1 ORDER BY Id").expect("the query");
    let all: Vec<String> = rows
        .query_map([implementation], |r| r.get(0))
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    for settings in all {
        let v: Value = serde_json::from_str(&settings).unwrap_or(Value::Null);
        for k in v.as_object().into_iter().flat_map(|o| o.keys()) {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    json!(names)
}

/// What Prowlarr's database `db` keeps of indexer `id`'s session ([`Step::Stored`]): its
/// stored settings' `token` (null when it has none) and its `IndexerStatus` row's `Cookies`
/// (as JSON) and `CookiesExpirationDate` (null without a row).
fn kept_session(db: &Path, id: u64) -> Value {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags, OptionalExtension};
    let db = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("Prowlarr's database");
    let settings: String = db
        .query_row("SELECT Settings FROM Indexers WHERE Id = ?1", [id as i64], |r| r.get(0))
        .expect("the indexer's row");
    let settings: Value = serde_json::from_str(&settings).expect("settings JSON");
    let status: Option<(Option<String>, Option<String>)> = db
        .query_row("SELECT Cookies, CookiesExpirationDate FROM IndexerStatus WHERE ProviderId = ?1", [id as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .expect("IndexerStatus");
    let cookies = status
        .as_ref()
        .and_then(|(c, _)| c.as_deref())
        .map(|c| serde_json::from_str::<Value>(c).unwrap_or_else(|_| json!(c)));
    let mut kept = json!({"settings_token": settings.get("token"), "status_row": status.is_some(), "status_cookies": cookies, "status_cookies_expire": status.and_then(|(_, e)| e)});
    // The SpeedApp family keeps its login's token in the hidden setting `apiKey`.
    if let Some(key) = settings.get("apiKey") {
        kept["settings_api_key"] = key.clone();
    }
    kept
}

/// One phase of the trackers `due`, in a Prowlarr of its own, written to their goldens.
fn record_phase(phase: Phase, due: &[&Tracker], dir: &Path, version: &str) {
    // Read before the bodies' folders are emptied: the stored tables' models are among them.
    let tables: Vec<(&Tracker, Vec<Group>)> = due.iter().map(|t| (*t, phase.groups(t))).collect();
    let mut stored = BTreeMap::new();
    for (t, groups) in &tables {
        let bodies = dir.join(phase.stem(t));
        let _ = std::fs::remove_dir_all(&bodies);
        std::fs::create_dir_all(&bodies).expect("bodies dir");
        stored.insert(t.name, (digest_of(t, phase, groups), cases_doc(groups, &bodies)));
    }
    let data = rig::run_dir().join(match phase {
        Phase::Cases => "prowlarr-native",
        Phase::Clocked => "prowlarr-native-clock",
    });
    let _ = std::fs::remove_dir_all(&data);
    let clock = (phase == Phase::Clocked).then(|| rig::Clock::new(&data));
    let prowlarr = rig::start_prowlarr_for_cases_clocked(&data, clock.as_ref());
    eprintln!("Prowlarr {} is up{}", prowlarr.version, if clock.is_some() { " on the stepped clock" } else { "" });
    if let Some(clock) = &clock {
        // Past Prowlarr's start-up window, in which failures do not climb its ladder:
        // a long-running Prowlarr is what the users have.
        clock.advance_to(clock.now() + dredgr_server::indexer::GRACE_S + 60);
    }
    let key = prowlarr.key.clone();
    if due.iter().any(|t| t.api_host) {
        // Names reach the mock through its proxy; the numbered hosts are local, not proxied.
        crate::compare_legacy::proxy_settings(&key);
    }
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let hosts = hosts(&tables, phase);
    let work: Vec<(&Tracker, Group, Value)> = tables
        .into_iter()
        .flat_map(|(t, groups)| {
            let item = schema_item(&schema, t).clone();
            groups.into_iter().map(move |g| (t, g, item.clone()))
        })
        .collect();
    let started = Instant::now();
    let at_fixed_api = |(t, _, _): &(&Tracker, Group, Value)| fixed_api(t.name).is_some();
    let threads =
        if clock.is_some() { 1 } else { rig::record_threads(work.iter().filter(|w| !at_fixed_api(w)).count()) };
    let one = |(t, g, item): &(&Tracker, Group, Value), clock: Option<&rig::Clock>| {
        record_group(
            &key,
            item,
            t,
            g,
            &hosts[&format!("{}/{}", t.name, g.name)],
            &dir.join(phase.stem(t)),
            &data.join("prowlarr.db"),
            clock,
        )
    };
    let done: Vec<Value> = match &clock {
        Some(clock) => work.iter().map(|w| one(w, Some(clock))).collect(),
        // The groups at one fixed API host share it, so they cannot tell their requests apart.
        None => par_map_apart(&work, threads, at_fixed_api, |w| one(w, None)),
    };
    println!("{} groups in {:.0} s ({threads} at once)", done.len(), started.elapsed().as_secs_f64());
    for t in due {
        let item = schema_item(&schema, t);
        let groups: Vec<&Value> =
            work.iter().zip(&done).filter(|((wt, _, _), _)| wt.name == t.name).map(|(_, d)| d).collect();
        for g in &groups {
            let line: Vec<String> = g["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .filter(|s| s["step"] != "site")
                .map(|s| {
                    let backoff = s["indexer_status"]["backoff_s"]
                        .as_i64()
                        .filter(|_| s["indexer_status"]["disabled"] == true)
                        .map(|b| format!("({b}s)"))
                        .unwrap_or_default();
                    format!(
                        "{}{}={}/{}{backoff}",
                        s["step"].as_str().unwrap_or(""),
                        s["case"].as_str().map(|c| format!(":{c}")).unwrap_or_default(),
                        s["status"].as_u64().map_or_else(String::new, |n| n.to_string()),
                        s["upstream"].as_array().map_or(0, Vec::len)
                    )
                })
                .collect();
            println!("{}/{:<12} {}", t.name, g["name"].as_str().unwrap_or(""), line.join(" "));
        }
        let mut doc = json!({"prowlarr": version, "tracker": t.name, "implementation": t.implementation, "digest": stored[t.name].0, "schema": item, "stored_settings": stored_settings(&data, t.implementation), "groups": groups, "cases": stored[t.name].1});
        if let Some(clock) = &clock {
            doc["clock_offset_s"] = json!(clock.offset());
        }
        std::fs::write(
            dir.join(format!("{}.json", phase.stem(t))),
            serde_json::to_string_pretty(&doc).expect("json") + "\n",
        )
        .expect("write golden");
    }
}

/// Runs `f` on every item, the results in the items' order: the items `alone` one at a time,
/// after the rest have run `threads` at a time.
fn par_map_apart<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    alone: impl Fn(&T) -> bool,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let (apart, together): (Vec<usize>, Vec<usize>) = (0..items.len()).partition(|&i| alone(&items[i]));
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for (i, r) in together.iter().zip(crate::corpus_search::par_map(&together, threads, |&i| f(&items[i]))) {
        out[*i] = Some(r);
    }
    for i in apart {
        out[i] = Some(f(&items[i]));
    }
    out.into_iter().map(|r| r.expect("every item ran")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every golden's stored table, read back, serializes byte for byte as its builder's table
    /// (the tracker's own groups), for both phases and for the Jackett goldens.
    #[test]
    fn stored_tables_are_the_builders() {
        let json = |g: &[Group]| serde_json::to_string(g).expect("a table serializes");
        for t in recorded() {
            for phase in [Phase::Cases, Phase::Clocked] {
                let built = phase.own(t);
                if !built.is_empty() {
                    let stored = stored_groups(&golden_dir(), &phase.stem(t));
                    assert!(json(&stored) == json(&built), "{}: the stored table is not the builder's", phase.stem(t));
                }
            }
        }
        for r in crate::compare_jackett::REFERENCES {
            let built = Phase::Cases.own(crate::compare_jackett::tracker(r));
            if !built.is_empty() {
                let stored = stored_groups(&crate::compare_jackett::golden_dir(), r.tracker);
                assert!(json(&stored) == json(&built), "jackett {}: the stored table is not the builder's", r.tracker);
            }
        }
    }

    #[test]
    fn items_apart_run_alone_after_the_rest() {
        let items: Vec<u32> = (0..12).collect();
        let running = std::sync::atomic::AtomicUsize::new(0);
        let most = std::sync::atomic::AtomicUsize::new(0);
        let order = std::sync::Mutex::new(Vec::new());
        let out = par_map_apart(
            &items,
            4,
            |i| i % 3 == 0,
            |&i| {
                let now = running.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                most.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                assert!(i % 3 != 0 || now == 1, "item {i} ran beside another");
                std::thread::sleep(std::time::Duration::from_millis(5));
                order.lock().unwrap().push(i);
                running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                i * 10
            },
        );
        assert_eq!(out, items.iter().map(|i| i * 10).collect::<Vec<_>>());
        let order = order.into_inner().unwrap();
        assert_eq!(order[order.len() - 4..], [0, 3, 6, 9]);
        assert!(most.into_inner() > 1, "the rest ran together");
    }

    #[test]
    fn every_group_has_its_own_host_and_site() {
        let all: Vec<&Tracker> = recorded().collect();
        let mut sites = std::collections::BTreeSet::new();
        for phase in [Phase::Cases, Phase::Clocked] {
            let tables: Vec<(&Tracker, Vec<Group>)> = all.iter().map(|t| (*t, phase.groups(t))).collect();
            let hosts = hosts(&tables, phase);
            let at_fixed_api = hosts.iter().filter(|(k, _)| k.split('/').next().and_then(fixed_api).is_some()).count();
            let distinct: std::collections::BTreeSet<&String> = hosts
                .iter()
                .filter(|(k, _)| k.split('/').next().and_then(fixed_api).is_none())
                .map(|(_, v)| v)
                .collect();
            assert_eq!(distinct.len() + at_fixed_api, hosts.len(), "groups at once never read each other's requests");
            for (t, groups) in &tables {
                for g in groups {
                    let h = &hosts[&format!("{}/{}", t.name, g.name)];
                    assert!(
                        if let Some(api) = fixed_api(t.name) {
                            h == api
                        } else if t.api_host {
                            h.starts_with("api.") && h.ends_with(".test")
                        } else {
                            h.starts_with(&format!("{}.", phase.net()))
                        },
                        "{}/{}: {h}",
                        t.name,
                        g.name
                    );
                }
            }
            for (t, groups) in &tables {
                for g in groups {
                    assert!(sites.insert(site_name(t.name, g.name)), "{}/{}: two groups of one name", t.name, g.name);
                    assert!(
                        matches!(g.steps.first(), Some(Step::Site { .. })),
                        "{}/{}: the site comes first",
                        t.name,
                        g.name
                    );
                    assert_eq!(g.name.starts_with("c-"), phase == Phase::Clocked, "{}/{}", t.name, g.name);
                    assert!(
                        phase == Phase::Clocked || !g.steps.iter().any(|s| matches!(s, Step::Past)),
                        "{}/{}: Past outside the clocked phase",
                        t.name,
                        g.name
                    );
                }
            }
        }
    }

    #[test]
    fn an_api_at_another_host_is_the_groups_site() {
        let t = &mteamtp::TRACKER;
        let base = site_at(t, "api.rows.mteamtp.test");
        assert_eq!(base, "https://kp.rows.mteamtp.test/");
        assert_eq!(api_of(&base), "https://api.rows.mteamtp.test/");
        assert_eq!(api_of("https://kp.m-team.cc/"), "https://api.m-team.cc/");
        assert_eq!(api_of("http://127.11.3.4:18080/"), "https://api.11.3.4:18080/");
        assert_eq!(
            with_base("{API}x {BASE}y", &base),
            "https://api.rows.mteamtp.test/x https://kp.rows.mteamtp.test/y"
        );
        let plain = TRACKERS.iter().find(|t| !t.api_host).expect("a tracker at its own address");
        assert_eq!(site_at(plain, "127.11.0.1"), format!("http://127.11.0.1:{}/", rig::MOCK_PORT));
        assert_eq!(site_at(&knaben::TRACKER, "api.knaben.org"), "https://knaben.org/");
        assert_eq!(api_of("https://knaben.org/"), "https://api.knaben.org/");
    }

    #[test]
    fn the_digest_follows_the_model() {
        let t = TRACKERS.iter().find(|t| !t.api_host).expect("a tracker at its own address");
        assert_eq!(digest(t, Phase::Cases), digest(t, Phase::Cases));
        assert_ne!(digest(t, Phase::Cases), digest(t, Phase::Clocked));
        let other = Tracker {
            name: t.name,
            implementation: t.implementation,
            groups: || vec![Group { name: "x", settings: vec![], steps: vec![Step::Caps] }],
            clocked: t.clocked,
            request_headers: &[],
            preset: None,
            api_host: false,
        };
        assert_ne!(digest(t, Phase::Cases), digest(&other, Phase::Cases));
        assert_eq!(digest(t, Phase::Clocked), digest(&other, Phase::Clocked));
    }

    /// Every native tracker's settings are those Prowlarr stores (`stored_settings`, the names a
    /// backup holds) by name, and fields of Prowlarr's schema for it (the golden's `schema`, its
    /// API) by kind, the schema's name matched without case (PassThePopcorn's stored `apiUser` is
    /// the schema's `aPIUser`), so a Prowlarr backup's settings are read by the importer as they
    /// are (`import::plan`). An API key is a secret in dredgr where Prowlarr's schema has a
    /// text box marked `apiKey`, and so is a cookie.
    #[test]
    fn native_settings_are_prowlarrs_fields() {
        for t in TRACKERS {
            let doc: Value = serde_json::from_str(
                &std::fs::read_to_string(rig::root().join(format!(
                    "verify/golden/prowlarr-{}/native/{}.json",
                    rig::pin("PROWLARR_VERSION"),
                    t.name
                )))
                .expect("golden"),
            )
            .expect("JSON");
            let spec = dredgr_native::TRACKERS
                .iter()
                .find(|s| s.implementation == t.implementation)
                .unwrap_or_else(|| panic!("{}: no native tracker named {}", t.name, t.implementation));
            let fields = doc["schema"]["fields"].as_array().expect("fields");
            let stored = doc["stored_settings"].as_array().expect("stored_settings");
            for s in spec.settings {
                let f = fields
                    .iter()
                    .find(|f| f["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(s.name)))
                    .unwrap_or_else(|| panic!("{}: {} is not a field of Prowlarr's schema", t.name, s.name));
                // Prowlarr leaves a null setting out of what it stores (NorBits' 2FA code, unset
                // in the recorded indexer): an optional one whose schema value is null and whose
                // schema name is exactly dredgr's may be absent.
                let null_left_out = !s.required && f["value"].is_null() && f["name"] == s.name;
                assert!(
                    null_left_out || stored.iter().any(|n| n == s.name),
                    "{}: Prowlarr stores no setting {} ({stored:?})",
                    t.name,
                    s.name
                );
                let want: &[(&str, &str)] = match s.kind {
                    dredgr_native::SettingKind::Text => &[("textbox", "userName"), ("textbox", "normal")],
                    // A cookie is a login: a secret in dredgr where Prowlarr's schema shows it too
                    // (Torrent RSS Feed's; EXPLAINED `torrentrss-cookie-secret`).
                    dredgr_native::SettingKind::Password if s.name == "cookie" => {
                        &[("textbox", "password"), ("textbox", "normal")]
                    }
                    // So is a passkey (SceneHD's; EXPLAINED `scenehd-passkey-secret`).
                    dredgr_native::SettingKind::Password if s.name == "passkey" => &[
                        ("password", "password"),
                        ("textbox", "apiKey"),
                        ("textbox", "password"),
                        ("textbox", "normal"),
                    ],
                    dredgr_native::SettingKind::Password => {
                        &[("password", "password"), ("textbox", "apiKey"), ("textbox", "password")]
                    }
                    dredgr_native::SettingKind::Checkbox => &[("checkbox", "normal")],
                    dredgr_native::SettingKind::MultiSelect(_) | dredgr_native::SettingKind::Select(_) => {
                        &[("select", "normal")]
                    }
                    dredgr_native::SettingKind::Number => &[("number", "normal")],
                };
                assert!(
                    want.iter().any(|(ty, privacy)| f["type"] == *ty && f["privacy"] == *privacy),
                    "{}: {}: {} {}",
                    t.name,
                    s.name,
                    f["type"],
                    f["privacy"]
                );
                // A multi-select offers Prowlarr's options; a checkbox defaults as Prowlarr's
                // (HDBits' `useFilenames` is ticked).
                if let dredgr_native::SettingKind::MultiSelect(options) | dredgr_native::SettingKind::Select(options) =
                    s.kind
                {
                    let theirs: Vec<String> = f["selectOptions"]
                        .as_array()
                        .expect("selectOptions")
                        .iter()
                        .map(|o| o["value"].to_string())
                        .collect();
                    assert_eq!(
                        options.iter().map(|(v, _)| (*v).to_string()).collect::<Vec<_>>(),
                        theirs,
                        "{}: {}",
                        t.name,
                        s.name
                    );
                }
                if s.kind == dredgr_native::SettingKind::Checkbox {
                    assert_eq!(s.default, f["value"].to_string(), "{}: {}: the default", t.name, s.name);
                }
            }
            // A hidden field holding the login's session is the session's (the SpeedApp
            // family's `apiKey`), not a setting.
            let session = dredgr_native::stored_session(t.implementation, &Value::Null).map(|(n, _)| n);
            for f in fields
                .iter()
                .filter(|f| !(f["hidden"] == "hidden" && f["name"].as_str() == session))
                .filter_map(|f| f["name"].as_str())
            {
                assert!(
                    spec.settings.iter().any(|s| s.name.eq_ignore_ascii_case(f))
                        || f == "baseUrl"
                        || f.starts_with("baseSettings.")
                        || f.starts_with("torrentBaseSettings."),
                    "{}: Prowlarr's field {f} is not one of dredgr's settings",
                    t.name
                );
            }
        }
    }
}
