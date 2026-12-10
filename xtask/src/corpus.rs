//! `cargo xtask corpus`: the upstream definitions themselves, run through the pinned Prowlarr and
//! through dredgr, compared (the coverage levels L0 to L3 that `docs/COVERAGE.md` counts).
//!
//! Every definition keeps its own text except `links`, which is rewritten to a mock site on its
//! own loopback address (`127.10.x.y`, from a hash of its id: [`hosts`]); the mock answers by
//! host, so paths that start at the site's root still reach it. Prowlarr loads the rewritten copies as custom definitions. The run
//! records, per definition, the level it reached and why it stopped there:
//!
//! - L0: dredgr's strict loader accepts it (and whether the search flow can run it);
//! - L1: Prowlarr's `t=caps` document equals dredgr's, character for character, apart from the
//!   server title.
//! - L2: the requests of a query matrix against a page without rows equal Prowlarr's
//!   (`corpus_search`; logins in `corpus_login`).
//! - L3: on a page of rows generated from the definition's own selectors (`corpus_pages` for
//!   JSON, `corpus_html` for HTML), Prowlarr's feed items equal the ones dredgr writes; the case is
//!   added to the L2 golden with its page, so `cargo test` replays it too.
//!
//! Outputs, all rewritten by every run and never edited by hand: Prowlarr's answers in
//! `verify/golden/prowlarr-<version>/corpus/<id>/` (which `cargo test` replays), the coverage
//! record `coverage/definitions.json` and its rendering `docs/COVERAGE.md`.
//! Prowlarr's answers in the committed records are reused wherever the run would send what they
//! were asked with (their `inputs` digests) and the mock still answers their requests as it did
//! (`corpus_answers`); only the rest is asked.
//! Nothing here leaves loopback; the run happens inside the rig namespace.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dredgr_engine::date::Zone;
use dredgr_engine::definition::{Definition, ResponseKind, Severity, load};
use dredgr_engine::search::CompiledDefinition;
use dredgr_server::torznab;
use serde_json::{Value, json};

use crate::compare::{SystemZone, api, mock};
use crate::corpus_html;
use crate::corpus_login;
use crate::corpus_pages;
use crate::corpus_search::{self, Job, Page};
use crate::http;
use crate::rig;
use crate::{corpus_answers, corpus_grab};

pub(crate) struct Source {
    pub id: String,
    /// Path under `vendor/indexers/definitions/`, such as `v11/abtorrents.yml`; for one of
    /// Jackett's ([`corpus_sources`]), `jackett/<file name>`.
    pub file: String,
    pub text: String,
    pub sha1: String,
}

/// Every definition Prowlarr would use: `v11`, with a file of the same name in `v12` taking its
/// place.
pub(crate) fn sources() -> Vec<Source> {
    let base = rig::root().join("vendor/indexers/definitions");
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for v in ["v11", "v12"] {
        let dir = base.join(v);
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e} (run rig/fetch.sh definitions)", dir.display()));
        for e in entries.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".yml") {
                by_name.insert(stem.to_string(), format!("{v}/{name}"));
            }
        }
    }
    by_name
        .into_iter()
        .map(|(id, file)| {
            let bytes = std::fs::read(base.join(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let sha1 = hex(&dredgr_engine::sha1::sha1(&bytes));
            let text = String::from_utf8(bytes).unwrap_or_else(|_| panic!("{file} is not UTF-8"));
            Source { id, file, text, sha1 }
        })
        .collect()
}

/// The definitions the corpus runs: [`sources`], then the pinned Jackett's files that dredgr
/// takes despite Prowlarr/Indexers' blocklist (`upstream::TAKEN_DESPITE_BLOCKLIST`), which
/// Prowlarr loads as custom definitions like the rest. None of them is among [`sources`].
pub(crate) fn corpus_sources() -> Vec<Source> {
    let mut all = sources();
    for name in dredgr_server::upstream::TAKEN_DESPITE_BLOCKLIST {
        let file = format!("jackett/{name}");
        let path = source_path(&file);
        let bytes =
            std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e} (run rig/fetch.sh jackett)", path.display()));
        let id = name.strip_suffix(".yml").expect("a .yml name").to_string();
        assert!(all.iter().all(|s| s.id != id), "{id} is also a Prowlarr/Indexers definition");
        let sha1 = hex(&dredgr_engine::sha1::sha1(&bytes));
        let text = String::from_utf8(bytes).unwrap_or_else(|_| panic!("{name} is not UTF-8"));
        all.push(Source { id, file, text, sha1 });
    }
    all
}

pub(crate) fn source_path(file: &str) -> PathBuf {
    match file.strip_prefix("jackett/") {
        Some(name) => {
            rig::root().join(format!("vendor/jackett/{}/Jackett/Definitions/{name}", rig::pin("JACKETT_VERSION")))
        }
        None => rig::root().join("vendor/indexers/definitions").join(file),
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The definition text with its top-level `links` list replaced by the one URL. Everything else,
/// comments and `legacylinks` included, stays as written.
pub(crate) fn rewrite_links(text: &str, url: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    let mut done = false;
    while let Some(line) = lines.next() {
        out.push_str(line);
        out.push('\n');
        if done || line.trim_end() != "links:" {
            continue;
        }
        while let Some(next) = lines.peek() {
            let top = next.starts_with(|c: char| !c.is_whitespace() && c != '#' && c != '-');
            if top {
                break;
            }
            lines.next();
        }
        out.push_str(&format!("  - {url}\n"));
        done = true;
    }
    done.then_some(out)
}

/// Hosts written into search paths instead of taken from `links`, each a prefix of the path's
/// text: rewritten to the mock site's URL as plain text, so these searches reach the mock too
/// (thepiratebay and yts name their API host in a setting, polishtracker-api writes it out). Not
/// `{{ .Config.sitelink }}`: what a path's actions print is encoded.
const PATH_HOSTS: &[&str] = &[
    "https://{{ .Config.apiurl }}/",
    "https://{{ .Config.api-url }}/",
    "https://api.pte.nu/",
    "https://foro.unionfansub.com/",
];

/// The definition text with every search or login `path:` that starts with one of [`PATH_HOSTS`]
/// starting at `url` instead. Nothing else changes. dredgr's side of the corpus run reads its
/// definition through this as well.
pub(crate) fn rewrite_hosts(text: &str, url: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start().trim_start_matches("- ");
        let rewritten = trimmed.strip_prefix("path: ").and_then(|v| {
            let (quote, v) = v.strip_prefix('"').map_or(("", v), |r| ("\"", r));
            PATH_HOSTS
                .iter()
                .find_map(|h| v.strip_prefix(h))
                .map(|rest| format!("{}path: {quote}{url}{rest}", &line[..line.len() - trimmed.len()]))
        });
        out.push_str(rewritten.as_deref().unwrap_or(line));
        out.push('\n');
    }
    out
}

/// Addresses of a `/16` a mock host can take: third octet 0 to 255, last 1 to 254.
const HOST_SLOTS: u32 = 256 * 254;

/// The mock host of every definition id: a hash of the id itself, so a definition keeps its
/// address when others come or go (its recorded answers name it). Two ids on one address:
/// the later one in id order takes the next free one.
pub(crate) fn hosts<'a>(ids: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    hosts_in("127.10", ids)
}

/// `hosts` in the `/16` given by its first two octets (`127.5` for `login`'s scenarios).
pub(crate) fn hosts_in<'a>(net: &str, ids: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut ids: Vec<&str> = ids.into_iter().collect();
    ids.sort_unstable();
    let mut taken = std::collections::HashSet::new();
    let mut out = BTreeMap::new();
    for id in ids {
        let h = dredgr_engine::sha1::sha1(id.as_bytes());
        let mut slot = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) % HOST_SLOTS;
        while !taken.insert(slot) {
            slot = (slot + 1) % HOST_SLOTS;
        }
        out.insert(id.to_string(), format!("{net}.{}.{}", slot / 254, 1 + slot % 254));
    }
    out
}

/// Bumped whenever the form of a record or what an `inputs` digest covers changes: every
/// recorded answer is then asked again once.
const RECORD_FORMAT: u32 = 2;

/// What was sent to Prowlarr and the mock for one record, as labelled, length-prefixed parts;
/// its SHA-1 is the record's `inputs` digest. Parts are the bytes as sent, never a list of
/// what might matter.
pub(crate) struct Inputs(Vec<u8>);

impl Inputs {
    pub(crate) fn new() -> Inputs {
        Inputs(Vec::new())
    }

    pub(crate) fn add(&mut self, label: &str, bytes: &[u8]) -> &mut Inputs {
        self.0.extend_from_slice(label.as_bytes());
        self.0.push(0);
        self.0.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        self.0.extend_from_slice(bytes);
        self
    }

    pub(crate) fn digest(&self) -> String {
        hex(&dredgr_engine::sha1::sha1(&self.0))
    }
}

/// The digest of what every record of a run shares and the run itself does not send: the record
/// format, the rig's pins (Prowlarr's version among them), the running mock's log format (what
/// its answers are checked by, not its source), and the host's OS release, ICU
/// libraries and time zone (Prowlarr orders custom categories with ICU and reads dates in the
/// local zone).
fn run_inputs() -> String {
    let root = rig::root();
    let mut i = Inputs::new();
    i.add("format", &RECORD_FORMAT.to_le_bytes());
    i.add("pins", &std::fs::read(root.join("rig/pins.env")).expect("rig/pins.env"));
    let stats = mock("GET", "/__mock/stats", None).json();
    let log_format = stats["log_format"].as_u64().expect("the mock's stats name its log format");
    i.add("mock log format", &log_format.to_le_bytes());
    i.add("os-release", &std::fs::read("/etc/os-release").unwrap_or_default());
    let mut icu: Vec<String> = ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib"]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("libicu"))
        .collect();
    icu.sort();
    i.add("icu", icu.join("\n").as_bytes());
    let zone = std::fs::read_link("/etc/localtime").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    i.add("zone", format!("{zone}\n{}", std::env::var("TZ").unwrap_or_default()).as_bytes());
    i.digest()
}

struct Phases {
    last: Instant,
    done: Vec<(&'static str, f64)>,
    /// CPU during the phases that ask Prowlarr many definitions at once.
    cpu: Vec<(&'static str, rig::CpuUse)>,
}

impl Phases {
    fn done(&mut self, name: &'static str) {
        self.done.push((name, self.last.elapsed().as_secs_f64()));
        self.last = Instant::now();
    }
}

/// What Prowlarr must still be asked about a definition in this run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// Nothing: its record answers everything (or it does not load, and nothing is asked).
    Nothing,
    /// Everything: caps, the L2 cases and L3, in one session of Prowlarr's.
    Whole,
    /// L3 alone: caps and L2 come from the record. Only definitions without a login.
    L3,
}

struct Entry {
    src: Source,
    host: String,
    url: String,
    /// The first error of dredgr's loader, if any.
    load_error: Option<String>,
    compiled: Option<CompiledDefinition>,
    /// The definition as Prowlarr loads it (links rewritten).
    rewritten: Option<String>,
    prowlarr_id: Option<u64>,
    /// Why Prowlarr has no indexer for it.
    prowlarr_error: Option<String>,
    caps: Option<(u16, String)>,
    /// Equal, with the declared difference it needed if any, or the first difference.
    l1: Option<Result<Option<&'static str>, String>>,
    /// The page without rows every request of the definition is answered with.
    page: Option<Page>,
    /// Settings Prowlarr's indexer was given beyond the definition's defaults (placeholders).
    settings: Vec<(String, String)>,
    /// The mock site's session and login routes (`get`, `post` and `form` logins), or why they
    /// could not be set up.
    login_site: Option<Result<Value, String>>,
    /// L2's golden document, when the definition went through it.
    l2_golden: Option<Value>,
    /// Equal (`true` when every planned case ran), or the differences.
    l2: Option<Result<bool, Vec<String>>>,
    /// L3 (JSON definitions): the generated page, or why there is none.
    l3_page: Option<Result<corpus_pages::Generated, String>>,
    /// The whole record replayed with the L3 case: equal, or the differences.
    l3: Option<Result<bool, Vec<String>>>,
    /// A definition with a download block: the grab on its L3 page (`corpus_grab`), or
    /// why there is none. Its case follows L3's in the record.
    grab: Option<Result<corpus_grab::Plan, String>>,
    /// Prowlarr's schema entry the indexer item was made of (kept with the caps, so that the
    /// item can be made again without Prowlarr).
    schema: Option<Value>,
    /// Every configuration of the mock site, as PUT or as it would be, in order.
    sent: Vec<String>,
    /// `inputs` digests: up to the caps (definition copy, indexer item), up to L2 (and the
    /// site and the cases), and up to L3 (and its page and parameters).
    inputs_caps: Option<String>,
    inputs_l2: Option<String>,
    inputs_l3: Option<String>,
    /// The clock of its L2 cases and login site: the run's, or its record's when reused.
    now: i64,
    /// The committed record (`caps.json`, `search.json`) the run may reuse.
    recorded: Option<(Value, Option<Value>)>,
    ask: Ask,
    /// Reused, but asked again to check that Prowlarr still answers as recorded (`CORPUS_SPOT`);
    /// its record is what is written.
    spot: bool,
}

/// Fill Prowlarr's schema entry for a definition: the mock's URL, and every empty text setting
/// with a placeholder (cookies, user names, passwords, API keys). Also the definition settings
/// that were given a placeholder, for dredgr's side.
fn indexer_item(schema: &Value, e: &Entry) -> (Value, Vec<(String, String)>) {
    let def = &e.compiled.as_ref().expect("compiled").definition;
    let mut settings = Vec::new();
    let mut item = schema.clone();
    // Added disabled: Prowlarr tests an enabled indexer when it is added, `forceSave` or not, and
    // refuses it when the test search fails or finds nothing. A bulk edit enables them all.
    item["enable"] = json!(false);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(format!("corpus {}", e.src.id));
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(e.url);
            continue;
        }
        // A select whose default is not one of its options (korsar's `sort: t`, rousi-pro's
        // `type: DESC`) makes every search of Prowlarr fail before it sends anything (index out of
        // range); Prowlarr's first option is chosen on both sides, as a user would. Prowlarr lists
        // the options in its own order (korsar's `i` first, written last), so the option is found
        // by its label.
        if let Some(options) = field["selectOptions"].as_array()
            && !options.is_empty()
            && !options.iter().any(|o| o["value"] == field["value"])
            && let Some(s) =
                def.settings.iter().flatten().find(|s| field["name"] == s.name.as_str() && s.kind == "select")
            && let Some((key, _)) = s.options.iter().find(|(_, label)| options[0]["name"] == label.as_str())
        {
            field["value"] = options[0]["value"].clone();
            settings.push((s.name.clone(), key.clone()));
            continue;
        }
        let empty = field["value"].is_null() || field["value"] == "";
        if empty && matches!(field["type"].as_str(), Some("textbox" | "password")) {
            let value = if field["name"] == "cookie" { "dredgr=placeholder" } else { "dredgr" };
            field["value"] = json!(value);
            let name = field["name"].as_str().unwrap_or("");
            if def.settings.iter().flatten().any(|s| s.name == name) {
                settings.push((name.to_string(), value.to_string()));
            }
        }
    }
    (item, settings)
}

/// dredgr's caps document, with Prowlarr's server title so the two can be compared whole
/// (`verify/EXPLAINED.toml`: server title).
pub(crate) fn dredgr_caps(compiled: &CompiledDefinition) -> String {
    let mut ours = String::new();
    torznab::write_caps(&mut ours, &compiled.definition, &compiled.categories);
    ours.replace(&format!("<server title=\"{}\" />", torznab::SERVER_TITLE), "<server title=\"Prowlarr\" />")
}

/// Prowlarr's caps document against dredgr's: equal, or equal but for the order of custom
/// categories (`verify/EXPLAINED.toml`: Prowlarr orders their names with the host's ICU collation,
/// dredgr by lower-cased code points), or the first difference.
pub(crate) fn caps_compare(prowlarr: &str, dredgr: &str) -> Result<Option<&'static str>, String> {
    if prowlarr == dredgr {
        return Ok(None);
    }
    // Custom categories are the `<category>` lines with ids from 100000 on, written together.
    let custom_sorted = |doc: &str| -> Vec<String> {
        let is_custom = |l: &str| {
            l.strip_prefix("    <category id=\"")
                .and_then(|r| r.split('"').next())
                .and_then(|id| id.parse::<u32>().ok())
                .is_some_and(|id| id >= 100_000)
        };
        let mut out: Vec<String> = Vec::new();
        let mut run: Vec<&str> = Vec::new();
        for line in doc.lines() {
            if is_custom(line) {
                run.push(line);
                continue;
            }
            run.sort_unstable();
            out.extend(run.drain(..).map(str::to_string));
            out.push(line.to_string());
        }
        run.sort_unstable();
        out.extend(run.drain(..).map(str::to_string));
        out
    };
    if custom_sorted(prowlarr) == custom_sorted(dredgr) {
        Ok(Some("custom category order"))
    } else {
        Err(first_difference(prowlarr, dredgr))
    }
}

/// The first line where two texts differ, as `line N: prowlarr … | dredgr …`.
pub(crate) fn first_difference(p: &str, d: &str) -> String {
    let (mut pl, mut dl) = (p.lines(), d.lines());
    let mut n = 0;
    loop {
        n += 1;
        match (pl.next(), dl.next()) {
            (None, None) => return "equal".into(),
            (a, b) if a == b => {}
            (a, b) => return format!("line {n}: prowlarr {a:?} | dredgr {b:?}"),
        }
    }
}

pub(crate) fn kind_of(def: &Definition) -> &'static str {
    let mut kinds: Vec<&str> = def
        .search
        .paths
        .iter()
        .map(|p| match p.response {
            ResponseKind::Json => "json",
            ResponseKind::Xml => "xml",
            ResponseKind::Html => "html",
        })
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    match kinds.as_slice() {
        [] | ["html"] => "html",
        ["json"] => "json",
        ["xml"] => "xml",
        _ => "mixed",
    }
}

pub(crate) fn login_of(def: &Definition) -> String {
    match &def.login {
        None => "none".into(),
        Some(l) => l.method.clone().unwrap_or_else(|| "(none)".into()),
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let started = Instant::now();
    let version = rig::pin("PROWLARR_VERSION");
    // `CORPUS_ONLY=a,b`: those definitions only (their hosts stay the same).
    let only: Option<Vec<String>> =
        std::env::var("CORPUS_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
    // `CORPUS_FRESH=1`: reuse no record; `CORPUS_REASK=a,b`: not those; `CORPUS_SPOT=n`: how many
    // reused definitions are asked again whenever Prowlarr runs.
    let fresh = std::env::var("CORPUS_FRESH").is_ok_and(|v| v == "1");
    let reask: Vec<String> = std::env::var("CORPUS_REASK")
        .ok()
        .map(|v| v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    let spot_count: usize =
        std::env::var("CORPUS_SPOT").ok().map(|v| v.parse().expect("CORPUS_SPOT is a number")).unwrap_or(8);
    let mut phases = Phases { last: Instant::now(), done: Vec::new(), cpu: Vec::new() };
    let mock = rig::start_mock();
    let run_inputs = run_inputs();
    let golden = golden_dir();
    let zone = SystemZone::new();
    let now = http::now_us() as i64 / 1_000_000;
    let all = corpus_sources();
    let mut hosts = hosts(all.iter().map(|s| s.id.as_str()));
    let mut entries: Vec<Entry> = all
        .into_iter()
        .filter(|s| only.as_ref().is_none_or(|o| o.contains(&s.id)))
        .map(|src| {
            let host = hosts.remove(&src.id).expect("a host per definition");
            let url = format!("http://{host}:{}/", rig::MOCK_PORT);
            #[rustfmt::skip]
            let e = Entry { src, host, url, load_error: None, compiled: None, rewritten: None, prowlarr_id: None, prowlarr_error: None, caps: None, l1: None, page: None, settings: Vec::new(), login_site: None, l2_golden: None, l2: None, l3_page: None, l3: None, grab: None, schema: None, sent: Vec::new(), inputs_caps: None, inputs_l2: None, inputs_l3: None, now, recorded: None, ask: Ask::Nothing, spot: false };
            e
        })
        .collect();

    for e in &mut entries {
        let loaded = load(&rewrite_hosts(&e.src.text, &e.url));
        if let Some(d) = loaded.diagnostics.iter().find(|d| d.severity == Severity::Error) {
            e.load_error = Some(format!("{} (line {}): {}", d.path, d.line, d.message));
            continue;
        }
        let def = loaded.definition.expect("a definition without errors");
        let Some(text) = rewrite_links(&rewrite_hosts(&e.src.text, &e.url), &e.url) else {
            e.load_error = Some("no top-level `links` list to point at the mock".into());
            continue;
        };
        let copy = load(&text).definition.expect("the rewritten copy loads");
        assert_eq!(copy.links, vec![e.url.clone()], "{}: links not rewritten", e.src.id);
        assert_eq!(
            Definition { links: def.links.clone(), ..copy },
            def,
            "{}: the copy differs beyond its links",
            e.src.id
        );
        e.page = Some(corpus_search::empty_page(&def));
        e.compiled = Some(CompiledDefinition::new(def, loaded.diagnostics));
        e.rewritten = Some(text);
        let sent = site_config(e, e.page.as_ref().expect("page"), None);
        e.sent.push(sent);
        e.ask = Ask::Whole;
    }
    eprintln!(
        "corpus: {} definitions, {} load in dredgr",
        entries.len(),
        entries.iter().filter(|e| e.compiled.is_some()).count()
    );
    phases.done("L0");

    for e in entries.iter_mut().filter(|e| e.ask == Ask::Whole) {
        if !fresh && !reask.contains(&e.src.id) {
            e.recorded = read_record(&golden, &e.src.id);
        }
        reuse(e, &run_inputs, now, &zone);
    }
    let count = |ask: Ask| entries.iter().filter(|e| e.ask == ask).count();
    let (whole, l3_only) = (count(Ask::Whole), count(Ask::L3));
    eprintln!(
        "corpus: {} reused whole, {l3_only} with L3 to ask again, {whole} to ask whole",
        entries.iter().filter(|e| e.ask == Ask::Nothing && e.caps.is_some()).count()
    );
    phases.done("reuse");

    let mut spot_failures: Vec<String> = Vec::new();
    if whole + l3_only > 0 {
        let state = std::collections::hash_map::RandomState::new();
        let mut reused: Vec<usize> =
            (0..entries.len()).filter(|&i| entries[i].ask == Ask::Nothing && entries[i].caps.is_some()).collect();
        reused.sort_by_key(|&i| std::hash::BuildHasher::hash_one(&state, &entries[i].src.id));
        for &i in reused.iter().take(spot_count) {
            entries[i].spot = true;
            entries[i].ask = Ask::Whole;
        }
        let spot: Vec<&str> = entries.iter().filter(|e| e.spot).map(|e| e.src.id.as_str()).collect();
        eprintln!("corpus: asked again to check the records: {}", spot.join(", "));
        ask_prowlarr(&mut entries, &version, &run_inputs, now, &zone, mock.pid(), &mut phases);
        for e in entries.iter().filter(|e| e.spot) {
            spot_failures.extend(spot_check(e, &version).into_iter().map(|d| format!("{}: {d}", e.src.id)));
        }
    }

    let write = only.is_none() && spot_failures.is_empty();
    if write {
        write_outputs(&entries, &version, &golden);
    }
    phases.done("writing");

    let mut differences: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        if let Some(Err(why)) = &e.l1 {
            differences.entry(why.clone()).or_default().push(&e.src.id);
        }
    }
    println!(
        "corpus: {} definitions against Prowlarr {version} in {:.0} s",
        entries.len(),
        started.elapsed().as_secs_f64()
    );
    println!(
        "  phases (s): {}",
        phases.done.iter().map(|(name, s)| format!("{name} {s:.1}")).collect::<Vec<_>>().join(", ")
    );
    for (phase, cpu) in &phases.cpu {
        println!("  {phase}: {}", cpu.line());
    }
    println!(
        "  records reused: {} whole, {} but for L3; asked whole: {}; asked again to check: {}{}",
        entries.iter().filter(|e| e.ask == Ask::Nothing && e.caps.is_some()).count(),
        l3_only,
        whole,
        entries.iter().filter(|e| e.spot).count(),
        if fresh { " (CORPUS_FRESH=1)" } else { "" }
    );
    println!("  L0 (load): {}", entries.iter().filter(|e| e.compiled.is_some()).count());
    println!("  in Prowlarr: {}", entries.iter().filter(|e| e.caps.is_some()).count());
    println!("  L1 (caps equal): {}", entries.iter().filter(|e| matches!(e.l1, Some(Ok(_)))).count());
    println!(
        "    of them equal but for the order of custom categories (declared): {}",
        entries.iter().filter(|e| matches!(e.l1, Some(Ok(Some(_))))).count()
    );
    println!(
        "  L2 run (search flow runs it, login none, cookie, get, post or form): {}",
        entries.iter().filter(|e| e.l2.is_some()).count()
    );
    println!(
        "  L2 (requests equal, every case run): {}",
        entries.iter().filter(|e| matches!(e.l2, Some(Ok(true)))).count()
    );
    println!(
        "    requests equal, but Prowlarr failed a search and the rest was not run: {}",
        entries.iter().filter(|e| matches!(e.l2, Some(Ok(false)))).count()
    );
    println!(
        "  L3 run (requests equal): {}; page generated: {}",
        entries.iter().filter(|e| e.l3_page.is_some()).count(),
        entries.iter().filter(|e| matches!(e.l3_page, Some(Ok(_)))).count()
    );
    println!("  L3 (items equal): {}", entries.iter().filter(|e| matches!(e.l3, Some(Ok(true)))).count());
    println!(
        "  grabs through a download block: {} planned, {} asked, {} equal; not planned: {}",
        entries.iter().filter(|e| matches!(e.grab, Some(Ok(_)))).count(),
        entries.iter().filter(|e| has_grab_case(e)).count(),
        entries.iter().filter(|e| has_grab_case(e) && matches!(e.l3, Some(Ok(_)))).count(),
        entries
            .iter()
            .filter_map(|e| match &e.grab {
                Some(Err(why)) => Some(format!("{} ({why:.60})", e.src.id)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", ")
    );
    for e in &entries {
        if let Some(why) = e.load_error.as_ref().or(e.prowlarr_error.as_ref()) {
            println!("  {}: {why}", e.src.id);
        }
    }
    println!("\ncaps differences: {}", differences.values().map(Vec::len).sum::<usize>());
    for (why, ids) in &differences {
        println!("  x{:<3} {why}\n        {}", ids.len(), ids.join(", "));
    }
    let mut l2_kinds: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        match &e.l2 {
            Some(Err(d)) => {
                for line in d {
                    println!("  L2 {}: {line}", e.src.id);
                }
                l2_kinds.entry(l2_kind(&d[0])).or_default().push(&e.src.id);
            }
            Some(Ok(false)) => {
                l2_kinds
                    .entry(format!("Prowlarr failed: {}", prowlarr_failure(e.l2_golden.as_ref().unwrap())))
                    .or_default()
                    .push(&e.src.id);
            }
            _ => {}
        }
    }
    println!("\nL2 not reached: {}", l2_kinds.values().map(Vec::len).sum::<usize>());
    for (why, ids) in &l2_kinds {
        println!("  x{:<3} {why}\n        {}", ids.len(), ids.join(", "));
    }
    let mut l3_kinds: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        match (&e.l3_page, &e.l3) {
            (Some(Err(why)), _) => {
                l3_kinds.entry(format!("page not generated: {why:.80}")).or_default().push(&e.src.id)
            }
            (_, Some(Err(d))) => {
                for line in d {
                    println!("  L3 {}: {line}", e.src.id);
                }
                l3_kinds.entry(l2_kind(&d[0])).or_default().push(&e.src.id);
            }
            (_, Some(Ok(false))) => l3_kinds
                .entry(format!("Prowlarr failed: {}", prowlarr_failure(e.l2_golden.as_ref().unwrap())))
                .or_default()
                .push(&e.src.id),
            _ => {}
        }
    }
    println!("\nL3 not reached: {}", l3_kinds.values().map(Vec::len).sum::<usize>());
    for (why, ids) in &l3_kinds {
        println!("  x{:<3} {why}\n        {}", ids.len(), ids.join(", "));
    }
    if !spot_failures.is_empty() {
        println!(
            "\nPROWLARR NO LONGER ANSWERS {} REUSED RECORD(S) AS RECORDED; nothing written. Find what the inputs digest misses, or run with CORPUS_FRESH=1:",
            spot_failures.len()
        );
        for f in &spot_failures {
            println!("  {f}");
        }
        return false;
    }
    if write {
        println!("\nwritten: {}, coverage/definitions.json, docs/COVERAGE.md", golden.display());
    }
    differences.is_empty()
        && entries.iter().all(|e| e.load_error.is_some() || e.caps.is_some())
        && entries.iter().all(|e| !matches!(e.l2, Some(Err(_))) && !matches!(e.l3, Some(Err(_))))
}

/// A definition's committed record, if it has one: `caps.json` and `search.json`.
fn read_record(golden: &Path, id: &str) -> Option<(Value, Option<Value>)> {
    let dir = golden.join(id);
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .map(|t| serde_json::from_str::<Value>(&t).unwrap_or_else(|e| panic!("{id}/{name}: {e}")))
    };
    Some((read("caps.json")?, read("search.json")))
}

/// Takes from a definition's record what this run would ask again with the same inputs, by the
/// same code as a run that asks: the caps when the indexer item made of the recorded
/// schema entry digests the same, the L2 cases when the sites (the login site made at the
/// record's clock) and cases do, and L3 when its page does. Sets `ask` to what is left.
fn reuse(e: &mut Entry, run_inputs: &str, now: i64, zone: &dyn Zone) {
    let Some((caps, search)) = e.recorded.clone() else { return };
    if caps["schema"].is_null() {
        return;
    }
    caps_inputs(e, &caps["schema"], run_inputs);
    if caps["inputs"].as_str() != e.inputs_caps.as_deref() {
        return;
    }
    let status = caps["status"].as_u64().and_then(|s| u16::try_from(s).ok()).expect("caps status");
    take_caps(e, status, caps["body"].as_str().expect("caps body").to_string());
    prepare_l2(e, search.as_ref().and_then(|g| g["now"].as_i64()).unwrap_or(now), zone);
    if !l2_scope(e) {
        e.ask = Ask::Nothing;
        return;
    }
    let Some(g) = search.filter(|g| g["inputs"].as_str() == e.inputs_l2.as_deref()) else { return };
    let (g, l3) = without_l3(g);
    if !answers_hold(e, g["cases"].as_array().expect("cases"), &g["answers"]) {
        return;
    }
    finish_l2(e, g, zone);
    if matches!(e.l2, Some(Ok(true))) {
        generate_l3(e, zone);
        if matches!(e.l3_page, Some(Ok(_))) {
            match l3 {
                Some(r) if r.inputs.as_str() == e.inputs_l3.as_deref() && answers_hold(e, &r.cases, &r.answers) => {
                    add_l3_cases(e, r.cases, r.indexer, r.answers, zone)
                }
                _ => {
                    // A login's L3 follows its L2 cases in one session.
                    let login = login_of(&e.compiled.as_ref().unwrap().definition);
                    e.ask = if login == "none" { Ask::L3 } else { Ask::Whole };
                    return;
                }
            }
        }
    }
    e.ask = Ask::Nothing;
}

/// Whether the mock, configured as the site is last (`sent`), still answers the recorded
/// requests of `cases` as their record says (`answers`); why not is printed.
fn answers_hold(e: &Entry, cases: &[Value], answers: &Value) -> bool {
    let Some(recorded) = answers.as_str() else { return false };
    put(e.sent.last().expect("a site configuration"));
    let authority = e.url.trim_start_matches("http://").trim_end_matches('/');
    match corpus_answers::replay(&format!("corpus-{}", e.src.id), authority, cases) {
        Ok(now) if now == recorded => true,
        Ok(_) => {
            eprintln!("corpus: {}: the mock answers its recorded requests differently now; asked again", e.src.id);
            false
        }
        Err(why) => {
            eprintln!("corpus: {}: {why}; asked again", e.src.id);
            false
        }
    }
}

/// A record's L3 part: its cases (`l3-rss` and the grab that may follow it), the indexer they
/// name, their `inputs_l3` and `answers_l3`.
struct RecordedL3 {
    cases: Vec<Value>,
    indexer: Value,
    inputs: Value,
    answers: Value,
}

/// A recorded L2 golden without its L3 cases, as the L2 cases left it; and its L3 part.
fn without_l3(mut g: Value) -> (Value, Option<RecordedL3>) {
    let cases = g["cases"].as_array_mut().expect("cases");
    let Some(at) = cases.iter().position(|c| c["case"] == "l3-rss") else { return (g, None) };
    let taken: Vec<Value> = cases.drain(at..).collect();
    g["cases_planned"] = json!(g["cases_planned"].as_u64().expect("cases_planned") - taken.len() as u64);
    let map = g.as_object_mut().expect("an object");
    let indexer = map.remove("indexer").unwrap_or_default();
    let inputs = map.remove("inputs_l3").unwrap_or_default();
    let answers = map.remove("answers_l3").unwrap_or_default();
    (g, Some(RecordedL3 { cases: taken, indexer, inputs, answers }))
}

/// Everything the records did not answer, through Prowlarr: `Whole` definitions from the caps
/// on, `L3` ones their L3 case alone.
#[allow(clippy::too_many_arguments, reason = "the run's state, passed as it is held")]
fn ask_prowlarr(
    entries: &mut [Entry],
    version: &str,
    run_inputs: &str,
    now: i64,
    zone: &dyn Zone,
    mock_pid: u32,
    phases: &mut Phases,
) {
    let mut logged_before: BTreeMap<String, usize> = BTreeMap::new();
    for e in entries.iter_mut().filter(|e| e.ask != Ask::Nothing) {
        if e.ask == Ask::Whole {
            (e.caps, e.l1, e.login_site, e.l2_golden, e.l2, e.l3_page, e.l3, e.grab) =
                (None, None, None, None, None, None, None, None);
            (e.schema, e.inputs_caps, e.inputs_l2, e.inputs_l3) = (None, None, None, None);
            e.settings.clear();
            e.sent.truncate(1);
            e.now = now;
        }
        put(&e.sent[0]);
        logged_before.insert(e.src.id.clone(), corpus_search::site_log(&format!("corpus-{}", e.src.id)).len());
    }
    phases.done("mock setup");

    let data = rig::run_dir().join("prowlarr-corpus");
    let _ = std::fs::remove_dir_all(&data);
    let custom = data.join("Definitions/Custom");
    std::fs::create_dir_all(&custom).expect("custom definitions dir");
    for e in entries.iter().filter(|e| e.ask != Ask::Nothing) {
        let name = Path::new(&e.src.file).file_name().expect("file name");
        std::fs::write(custom.join(name), e.rewritten.as_deref().unwrap()).expect("write definition");
    }
    // Its download-link key written first: the first feeds with releases (the L3
    // asks, many at once) race to save it; an ask answered 500 is asked again, and the request
    // its site got the first time keeps the record from being reused.
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up after {:.1} s", prowlarr.version, prowlarr.ready_after.as_secs_f64());
    phases.done("Prowlarr start");
    let schema =
        api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let by_name: BTreeMap<&str, &Value> =
        schema.iter().filter_map(|s| Some((s["definitionName"].as_str()?, s))).collect();

    for e in entries.iter_mut().filter(|e| e.ask != Ask::Nothing) {
        let Some(s) = by_name.get(e.src.id.as_str()) else {
            assert!(
                e.ask == Ask::Whole,
                "{}: its caps were reused, but Prowlarr did not load the definition now",
                e.src.id
            );
            e.prowlarr_error = Some("Prowlarr did not load the definition".into());
            continue;
        };
        let recorded = e.inputs_caps.clone();
        let body = caps_inputs(e, s, run_inputs);
        if e.ask == Ask::L3 {
            assert_eq!(
                e.inputs_caps, recorded,
                "{}: Prowlarr's schema entry is not the recorded one (run with CORPUS_FRESH=1)",
                e.src.id
            );
        }
        let r = api(&prowlarr.key, "POST", "/api/v1/indexer?forceSave=true", Some(&body));
        if r.status == 201 {
            e.prowlarr_id = r.json()["id"].as_u64();
        } else {
            let v = r.json();
            let message =
                v[0]["errorMessage"].as_str().map_or_else(|| format!("{} {:.300}", r.status, r.body), str::to_string);
            assert!(
                e.ask == Ask::Whole,
                "{}: its caps were reused, but adding the indexer failed now: {message}",
                e.src.id
            );
            e.prowlarr_error = Some(format!("adding the indexer failed: {message}"));
        }
    }
    let ids: Vec<u64> = entries.iter().filter_map(|e| e.prowlarr_id).collect();
    let r = api(&prowlarr.key, "PUT", "/api/v1/indexer/bulk", Some(&json!({"ids": ids, "enable": true}).to_string()));
    assert!(r.status / 100 == 2, "enabling the indexers failed: {} {:.500}", r.status, r.body);
    eprintln!("corpus: {} indexers added to Prowlarr", ids.len());
    phases.done("adding indexers");

    for e in entries.iter_mut().filter(|e| e.ask == Ask::Whole) {
        let Some(id) = e.prowlarr_id else { continue };
        let url = rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={}", prowlarr.key));
        let reply = http::get(&url, 60).unwrap_or_else(|err| panic!("caps of {}: {err}", e.src.id));
        take_caps(e, reply.status, reply.body.replace(&prowlarr.key, "{APIKEY}"));
    }
    phases.done("L1");

    for e in entries.iter_mut().filter(|e| e.ask == Ask::Whole) {
        prepare_l2(e, now, zone);
        if e.sent.len() > 1 {
            put(&e.sent[1]);
        }
    }
    phases.done("login sites");
    let mut in_l2: Vec<usize> =
        (0..entries.len()).filter(|&i| entries[i].ask == Ask::Whole && l2_scope(&entries[i])).collect();
    let golden = golden_dir();
    let chains: Vec<usize> = in_l2.iter().map(|&i| l2_chain(&entries[i], &golden)).collect();
    let order = longest_first(&chains);
    in_l2 = order.iter().map(|&k| in_l2[k]).collect();
    let jobs: Vec<Job<'_>> = in_l2
        .iter()
        .map(|&i| {
            let e = &entries[i];
            let c = e.compiled.as_ref().unwrap();
            Job {
                site: format!("corpus-{}", e.src.id),
                prowlarr_id: e.prowlarr_id.unwrap(),
                definition: &c.definition,
                categories: &c.categories,
                page: e.page.as_ref().unwrap(),
            }
        })
        .collect();
    let threads = std::env::var("CORPUS_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(THREADS);
    eprintln!("corpus L2: {} definitions, {threads} at a time", jobs.len());
    let watched = [("Prowlarr", prowlarr.proc.pid()), ("mock", mock_pid), ("xtask", std::process::id())];
    let (answers, cpu) = rig::watch_cpu(&watched, || corpus_search::run_prowlarr(&jobs, &prowlarr.key, threads));
    eprintln!("corpus L2: {}", cpu.line());
    phases.cpu.push(("L2", cpu));
    drop(jobs);
    phases.done("L2");
    for (&i, answers) in in_l2.iter().zip(&answers) {
        let e = &mut entries[i];
        let c = e.compiled.as_ref().unwrap();
        let planned = corpus_search::cases(&c.definition, &c.categories).len();
        let mut g =
            corpus_search::golden(version, &e.src, &e.url, &e.settings, e.page.as_ref().unwrap(), e.now, answers);
        g["cases_planned"] = json!(planned);
        g["inputs"] = json!(e.inputs_l2);
        g["answers"] = json!(corpus_answers::digest(answers.iter().map(|a| (a.case.as_str(), &a.answers[..]))));
        finish_l2(e, g, zone);
    }
    phases.done("L2 replay");

    for e in entries.iter_mut().filter(|e| e.ask == Ask::Whole && matches!(e.l2, Some(Ok(true)))) {
        generate_l3(e, zone);
    }
    phases.done("L3 generation");
    let asked: Vec<usize> = (0..entries.len())
        .filter(|&i| entries[i].ask != Ask::Nothing && matches!(entries[i].l3_page, Some(Ok(_))))
        .collect();
    eprintln!("corpus L3: {} pages to ask", asked.len());
    for &i in &asked {
        put(entries[i].sent.last().expect("the L3 site"));
    }
    // Prowlarr's spacing of requests to one indexer, since its last L2 case.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let (answers, cpu) = rig::watch_cpu(&watched, || {
        corpus_search::par_map(&asked, threads, |&i| {
            let e = &entries[i];
            let site = format!("corpus-{}", e.src.id);
            let mut seen = corpus_search::site_log(&site).len();
            let page = &e.l3_page.as_ref().unwrap().as_ref().unwrap().page;
            let g = e.l2_golden.as_ref().unwrap();
            let params = corpus_search::pairs(&g["cases"][0]["params"]);
            let start = http::now_us() as i64 / 1_000_000;
            let answer = corpus_search::ask(
                &site,
                e.prowlarr_id.unwrap(),
                &prowlarr.key,
                "l3-rss".into(),
                params,
                &page.body,
                &mut seen,
            );
            // The clock when the answer came: `now` and `2 hours ago` on the page are read then (an
            // ask can first wait out Prowlarr's spacing of requests, seconds before it reads them);
            // Prowlarr read them at some time since `start`.
            let at = http::now_us() as i64 / 1_000_000;
            let grab = match &e.grab {
                Some(Ok(plan)) if answer.status == 200 => {
                    Some(grab_case(plan, &answer.body, &site, &prowlarr.key, &mut seen))
                }
                _ => None,
            };
            (start, at, answer, grab)
        })
    });
    phases.cpu.push(("L3 asks", cpu));
    phases.done("L3 asks");
    for (&i, (start, now, answer, grab)) in asked.iter().zip(answers) {
        let mut parts: Vec<(&str, &[String])> = vec![("l3-rss", &answer.answers[..])];
        if let Some((_, grab_answers)) = &grab {
            parts.push(("grab", &grab_answers[..]));
        }
        let answers_l3 = json!(corpus_answers::digest(parts));
        let grab = grab.map(|(case, _)| case);
        let e = &mut entries[i];
        let generated = e.l3_page.as_ref().unwrap().as_ref().unwrap();
        let mut case = corpus_search::case_json(&answer);
        case["page"] = generated.page.to_json();
        case["generated"] = json!({"rows_on_page": generated.planned, "rows_read_by_dredgr": generated.rows, "pages_tried": generated.tries});
        case["now"] = json!(now);
        case["asked"] = json!(start);
        if answer.status == 200 {
            case["feed"] = json!(answer.body);
        }
        let indexer = json!({"id": e.prowlarr_id, "name": format!("corpus {}", e.src.id)});
        add_l3_cases(e, std::iter::once(case).chain(grab).collect(), indexer, answers_l3, zone);
    }
    phases.done("L3 replay");

    // A record covers its answers only if Prowlarr sent the site nothing but its cases'
    // requests (none when the indexer was added, none between cases): else it is not reused.
    for e in entries.iter_mut().filter(|e| e.ask != Ask::Nothing) {
        let Some(g) = e.l2_golden.as_mut() else { continue };
        let cases = g["cases"].as_array().expect("cases");
        let from =
            if e.ask == Ask::L3 { cases.iter().position(|c| c["case"] == "l3-rss").unwrap_or(cases.len()) } else { 0 };
        let recorded: usize = cases[from..].iter().map(|c| c["upstream"].as_array().map_or(0, Vec::len)).sum();
        let logged = corpus_search::site_log(&format!("corpus-{}", e.src.id)).len() - logged_before[&e.src.id];
        if logged != recorded {
            eprintln!(
                "corpus: {}: its site logged {logged} requests, its record holds {recorded}; the record will not be reused",
                e.src.id
            );
            g["answers"] = Value::Null;
            g["answers_l3"] = Value::Null;
        }
    }
}

/// Prowlarr's grab of a planned release: item `plan.item` of its L3 feed, through its own
/// download link, as an app sends it; the case with the site's requests meanwhile, and the
/// digests of their answers.
fn grab_case(plan: &corpus_grab::Plan, feed: &str, site: &str, key: &str, seen: &mut usize) -> (Value, Vec<String>) {
    let links = crate::login::enclosures(feed);
    let mut case = json!({"case": "grab", "item": plan.item, "link": plan.link, "dredgr": plan.expect});
    let Some(link) = links.get(plan.item) else {
        case["answer"] = json!({"status": 0, "body": format!("Prowlarr's feed has {} items", links.len())});
        case["upstream"] = json!([]);
        return (case, Vec::new());
    };
    let (r, body) = http::request_bytes("GET", &link.replace("{APIKEY}", key), &[], None, 120)
        .unwrap_or_else(|err| panic!("{site} grab: {err}"));
    case["now"] = json!(http::now_us() as i64 / 1_000_000);
    case["answer"] = crate::login::grab_answer(&r, &body);
    let (upstream, answers) = corpus_search::upstream_since(site, seen, None);
    case["upstream"] = json!(upstream);
    (case, answers)
}

/// Prowlarr's indexer item for a definition, made of its schema entry, as POSTed; also sets the
/// settings it gave and the caps digest.
fn caps_inputs(e: &mut Entry, schema: &Value, run_inputs: &str) -> String {
    let (item, settings) = indexer_item(schema, e);
    e.settings = settings;
    let body = item.to_string();
    let name = Path::new(&e.src.file).file_name().expect("file name").to_string_lossy();
    let mut inputs = Inputs::new();
    inputs
        .add("run", run_inputs.as_bytes())
        .add("definition file", name.as_bytes())
        .add("definition", e.rewritten.as_deref().unwrap().as_bytes())
        .add("indexer", body.as_bytes());
    e.inputs_caps = Some(inputs.digest());
    e.schema = Some(schema.clone());
    body
}

/// Prowlarr's caps document (the API key taken out) and L1 on it.
fn take_caps(e: &mut Entry, status: u16, body: String) {
    let ours = dredgr_caps(e.compiled.as_ref().unwrap());
    if let Ok(dir) = std::env::var("CORPUS_DUMP")
        && body != ours
    {
        std::fs::create_dir_all(&dir).expect("dump dir");
        std::fs::write(Path::new(&dir).join(format!("{}.prowlarr.xml", e.src.id)), &body).expect("dump");
        std::fs::write(Path::new(&dir).join(format!("{}.dredgr.xml", e.src.id)), &ours).expect("dump");
    }
    e.l1 = Some(if status != 200 { Err(format!("Prowlarr answered {status}")) } else { caps_compare(&body, &ours) });
    e.caps = Some((status, body));
}

/// Before L2 (caps equal): a login site made at `now` for `get`, `post` and `form` logins, and
/// the L2 digest when L2 runs the definition.
fn prepare_l2(e: &mut Entry, now: i64, zone: &dyn Zone) {
    e.now = now;
    e.sent.truncate(1);
    e.login_site = None;
    e.inputs_l2 = None;
    if !matches!(e.l1, Some(Ok(_))) {
        return;
    }
    let c = e.compiled.as_ref().unwrap();
    if c.unsupported().is_none() && matches!(login_of(&c.definition).as_str(), "get" | "post" | "form") {
        let site = corpus_login::site(c, &e.url, &e.settings, e.page.as_ref().unwrap(), now, zone);
        if let Ok(extra) = &site {
            let sent = site_config(e, e.page.as_ref().unwrap(), Some(extra));
            e.sent.push(sent);
        }
        e.login_site = Some(site);
    }
    if !l2_scope(e) {
        return;
    }
    let c = e.compiled.as_ref().unwrap();
    let mut inputs = Inputs::new();
    inputs.add("caps", e.inputs_caps.as_deref().expect("caps inputs").as_bytes());
    for sent in &e.sent {
        inputs.add("site", sent.as_bytes());
    }
    let cases: Vec<Value> = corpus_search::cases(&c.definition, &c.categories)
        .into_iter()
        .map(|(name, params)| json!([name, params]))
        .collect();
    inputs.add("cases", Value::from(cases).to_string().as_bytes());
    e.inputs_l2 = Some(inputs.digest());
}

/// L2 on a golden document (asked now or reused).
fn finish_l2(e: &mut Entry, g: Value, zone: &dyn Zone) {
    e.l2 = Some(corpus_search::replay(&g, e.compiled.as_ref().unwrap(), zone));
    dump_search(e, &g);
    e.l2_golden = Some(g);
}

/// The L3 page of a definition whose L2 is equal, checked against dredgr's engine, and the
/// site that serves it with its digest.
fn generate_l3(e: &mut Entry, zone: &dyn Zone) {
    let c = e.compiled.as_ref().unwrap();
    let g = e.l2_golden.as_ref().unwrap();
    let config = corpus_search::config_of(g, c);
    let mut check = |page: &Page| corpus_search::first_case_on(g, c, page, zone);
    let generated = match kind_of(&c.definition) {
        "json" => corpus_pages::json_page(&c.definition, &c.categories, &config, &e.url, &mut check),
        "xml" => corpus_html::xml_page(&c.definition, &c.categories, &config, &e.url, &mut check),
        _ => corpus_html::html_page(&c.definition, &c.categories, &config, &e.url, &mut check),
    };
    if let Ok(p) = &generated {
        let login = e.login_site.as_ref().and_then(|l| l.as_ref().ok());
        e.grab = c.definition.download.is_some().then(|| plan_grab(g, c, &p.page, e.now, zone));
        let routes = match &e.grab {
            Some(Ok(plan)) => plan.routes.clone(),
            _ => Vec::new(),
        };
        let mut sent = site_config(e, &p.page, login);
        if !routes.is_empty() {
            sent = with_routes(&sent, routes);
        }
        // L3's ask follows the L2 cases in the same session of Prowlarr's (a login's cookie
        // is kept), so its digest covers L2's.
        let mut inputs = Inputs::new();
        inputs.add("l2", e.inputs_l2.as_deref().expect("L2 inputs").as_bytes()).add("site", sent.as_bytes());
        inputs.add("params", g["cases"][0]["params"].to_string().as_bytes());
        e.inputs_l3 = Some(inputs.digest());
        e.sent.push(sent);
    }
    e.l3_page = Some(generated);
}

/// The grab of a definition's L3 page (`corpus_grab`): planned on its L2 golden (the
/// cases before L3) and the L3 page, with the session dredgr's engine has after them.
pub(crate) fn plan_grab(
    g: &Value,
    c: &CompiledDefinition,
    page: &Page,
    now: i64,
    zone: &dyn Zone,
) -> Result<corpus_grab::Plan, String> {
    let (session, outcome) = corpus_search::l3_search(g, c, page, now, zone);
    let outcome = outcome.map_err(|e| format!("the L3 search failed: {e}"))?;
    corpus_grab::plan(
        c,
        &corpus_search::config_of(g, c),
        g["url"].as_str().expect("url"),
        &outcome,
        &session,
        now,
        zone,
    )
}

/// The L3 cases (asked now or reused: `l3-rss` and a grab) added to the L2 golden, and the
/// whole record replayed.
fn add_l3_cases(e: &mut Entry, cases: Vec<Value>, indexer: Value, answers: Value, zone: &dyn Zone) {
    let mut g = e.l2_golden.take().expect("an L2 golden");
    g["cases_planned"] = json!(g["cases_planned"].as_u64().unwrap_or(0) + cases.len() as u64);
    g["cases"].as_array_mut().unwrap().extend(cases);
    g["indexer"] = indexer;
    g["inputs_l3"] = json!(e.inputs_l3);
    g["answers_l3"] = answers;
    e.l3 = Some(corpus_search::replay(&g, e.compiled.as_ref().unwrap(), zone));
    dump_search(e, &g);
    e.l2_golden = Some(g);
}

fn dump_search(e: &Entry, g: &Value) {
    if let Ok(dir) = std::env::var("CORPUS_DUMP") {
        std::fs::create_dir_all(&dir).expect("dump dir");
        std::fs::write(
            Path::new(&dir).join(format!("{}.search.json", e.src.id)),
            serde_json::to_string_pretty(g).expect("json"),
        )
        .expect("dump");
    }
}

/// The two documents a definition's record is written as (`caps.json`, `search.json`); a spot
/// checked definition's are its record's.
fn documents(e: &Entry, version: &str) -> Option<(Value, Option<Value>)> {
    if e.spot { e.recorded.clone() } else { asked_documents(e, version) }
}

/// The two documents of what this run holds for a definition.
fn asked_documents(e: &Entry, version: &str) -> Option<(Value, Option<Value>)> {
    let (status, body) = e.caps.as_ref()?;
    let caps = json!({"prowlarr": version, "definition": e.src.id, "file": e.src.file, "sha1": e.src.sha1, "inputs": e.inputs_caps, "status": status, "body": body, "schema": e.schema});
    Some((caps, e.l2_golden.clone()))
}

/// A reused definition asked again: what differs from its record beyond the clock (`now`,
/// `asked`, L3 `pubDate`s, a back-off's end), Prowlarr's sealed links and indexer id, and the
/// digests (a login site made at the new clock may differ).
fn spot_check(e: &Entry, version: &str) -> Vec<String> {
    let (rec_caps, rec_search) = e.recorded.clone().expect("a spot check has a record");
    let Some((caps, search)) = asked_documents(e, version) else {
        return vec!["Prowlarr has no indexer for it now".into()];
    };
    let mut out = Vec::new();
    first_difference_in(&normalized(&rec_caps), &normalized(&caps), "caps.json", &mut out);
    let (a, b) = (rec_search.as_ref().map(normalized), search.as_ref().map(normalized));
    first_difference_in(&json!(a), &json!(b), "search.json", &mut out);
    out
}

/// A record document with what may change between two asks of the same inputs masked.
fn normalized(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| {
                    !matches!(k.as_str(), "now" | "asked" | "inputs" | "inputs_l3" | "answers" | "answers_l3")
                })
                .map(|(k, v)| (k.clone(), if k == "indexer" { json!(v["name"]) } else { normalized(v) }))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::String(s) => Value::String(masked(s)),
        other => other.clone(),
    }
}

/// A text with Prowlarr's sealed links, indexer ids, `pubDate`s and back-off ends masked.
fn masked(s: &str) -> String {
    let mut s = s.to_string();
    type Keep = fn(char) -> bool;
    let rules: [(&str, Keep); 5] = [
        ("link=", |c| c.is_ascii_alphanumeric() || "+/=_-%".contains(c)),
        ("prowlarrindexer id=\"", |c| c.is_ascii_digit()),
        (":9696/", |c| c.is_ascii_digit()),
        ("<pubDate>", |c| c != '<'),
        ("disabled till ", |c| c.is_ascii_digit() || "/: APM".contains(c)),
    ];
    for (start, keep) in rules {
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(i) = rest.find(start) {
            out.push_str(&rest[..i + start.len()]);
            rest = &rest[i + start.len()..];
            let end = rest.find(|c: char| !keep(c)).unwrap_or(rest.len());
            out.push('*');
            rest = &rest[end..];
        }
        out.push_str(rest);
        s = out;
    }
    s
}

/// The first place two documents differ, as `<what> <path>: recorded … | now …`.
fn first_difference_in(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    if !out.is_empty() || a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => {
            for (k, v) in x {
                first_difference_in(v, &y[k], &format!("{path}.{k}"), out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                first_difference_in(v, w, &format!("{path}[{i}]"), out);
            }
        }
        (Value::String(x), Value::String(y)) => {
            let lines = x.lines().count().max(y.lines().count());
            let pad = |t: &str| {
                t.lines().map(str::to_string).chain(std::iter::repeat(String::new())).take(lines).collect::<Vec<_>>()
            };
            match pad(x).into_iter().zip(pad(y)).enumerate().find(|(_, (l, m))| l != m) {
                Some((n, (l, m))) => out.push(format!("{path} line {}: recorded {l:?} | now {m:?}", n + 1)),
                None => out.push(format!("{path}: recorded {x:.300?} | now {y:.300?}")),
            }
        }
        _ => out.push(format!("{path}: recorded {:.300} | now {:.300}", a.to_string(), b.to_string())),
    }
}

/// Prowlarr's answers into `verify/golden/`, the coverage record and its rendering.
fn write_outputs(entries: &[Entry], version: &str, golden: &Path) {
    let _ = std::fs::remove_dir_all(golden);
    for e in entries {
        let Some((caps, search)) = documents(e, version) else { continue };
        let dir = golden.join(&e.src.id);
        std::fs::create_dir_all(&dir).expect("golden dir");
        std::fs::write(dir.join("caps.json"), serde_json::to_string_pretty(&caps).expect("json") + "\n")
            .expect("write caps");
        if let Some(g) = &search {
            std::fs::write(dir.join("search.json"), serde_json::to_string_pretty(g).expect("json") + "\n")
                .expect("write search");
        }
    }

    let record = coverage(entries, version);
    let coverage_dir = rig::root().join("coverage");
    std::fs::create_dir_all(&coverage_dir).expect("coverage dir");
    std::fs::write(coverage_dir.join("definitions.json"), serde_json::to_string_pretty(&record).expect("json") + "\n")
        .expect("write coverage");
    std::fs::write(rig::root().join("docs/COVERAGE.md"), render(&record)).expect("write COVERAGE.md");
}

/// The coverage record: one entry per definition, sorted by id.
fn coverage(entries: &[Entry], version: &str) -> Value {
    let defs: Vec<Value> = entries
        .iter()
        .map(|e| {
            let def = e.compiled.as_ref().map(|c| &c.definition);
            let no_row_to_compare = matches!(&e.l3_page, Some(Ok(p)) if p.rows == 0);
            let level = match (&e.compiled, &e.l1, &e.l2) {
                (None, _, _) => "none",
                (Some(_), Some(Ok(_)), Some(Ok(true))) if matches!(e.l3, Some(Ok(true))) && !no_row_to_compare => "L3",
                (Some(_), Some(Ok(_)), Some(Ok(true))) => "L2",
                (Some(_), Some(Ok(_)), _) => "L1",
                (Some(_), _, _) => "L0",
            };
            let stopped = e.load_error.clone().or_else(|| e.prowlarr_error.clone()).or_else(|| match (&e.l1, &e.l2) {
                (Some(Err(why)), _) => Some(format!("caps differ: {why}")),
                (_, Some(Err(d))) => Some(format!("requests differ: {}", d[0])),
                (_, Some(Ok(false))) => {
                    Some(format!("Prowlarr failed: {}", prowlarr_failure(e.l2_golden.as_ref().unwrap())))
                }
                (_, Some(Ok(true))) => match (&e.l3_page, &e.l3) {
                    (Some(Err(why)), _) => Some(format!("L3 page not generated: {why}")),
                    (_, Some(Err(d))) => Some(format!("items differ: {}", d[0])),
                    (_, Some(Ok(false))) => {
                        Some(format!("Prowlarr failed: {}", prowlarr_failure(e.l2_golden.as_ref().unwrap())))
                    }
                    (_, Some(Ok(true))) if no_row_to_compare => {
                        Some("L3 page generated, but neither dredgr nor Prowlarr keeps a row of it".into())
                    }
                    _ => None,
                },
                (_, None) if matches!(e.login_site, Some(Err(_))) => {
                    Some(format!("login site not generated: {}", e.login_site.as_ref().unwrap().as_ref().unwrap_err()))
                }
                (Some(Ok(_)), None) if e.compiled.as_ref().is_some_and(|c| c.unsupported().is_none()) => {
                    Some("L2 not run yet for this login".into())
                }
                _ => None,
            });
            json!({
                "id": e.src.id,
                "file": e.src.file,
                "sha1": e.src.sha1,
                "level": level,
                "kind": def.map(kind_of),
                "login": def.map(login_of),
                "privacy": def.and_then(|d| d.privacy).map(|p| format!("{p:?}").to_lowercase()),
                "search_flow": e.compiled.as_ref().map(|c| c.unsupported().map_or(json!(true), |why| json!(why))),
                "stopped_by": stopped,
                "grab": match &e.grab {
                    None if def.is_some_and(|d| d.download.is_some()) => json!("no L3 page to grab from"),
                    None => Value::Null,
                    Some(Err(why)) => json!(format!("not planned: {why}")),
                    Some(Ok(_)) if !has_grab_case(e) => json!("not asked"),
                    Some(Ok(_)) => match &e.l3 {
                        Some(Ok(_)) => json!("equal"),
                        _ => json!("differs or not run (see stopped_by)"),
                    },
                },
                "declared": match &e.l1 {
                    Some(Ok(Some(what))) => json!([what]),
                    _ => json!([]),
                },
            })
        })
        .collect();
    json!({"prowlarr": version, "levels": "L0 loads in dredgr; L1 caps equal Prowlarr's; L2 the requests of the query matrix equal Prowlarr's; L3 the feed items of a generated page equal Prowlarr's", "definitions": defs})
}

/// Whether a definition's record holds a grab case.
fn has_grab_case(e: &Entry) -> bool {
    e.l2_golden.as_ref().and_then(|g| g["cases"].as_array()).is_some_and(|c| c.iter().any(|c| c["case"] == "grab"))
}

/// `docs/COVERAGE.md` from the coverage record.
fn render(record: &Value) -> String {
    let defs = record["definitions"].as_array().expect("definitions");
    let count = |f: &dyn Fn(&Value) -> bool| defs.iter().filter(|d| f(d)).count();
    let mut out = String::new();
    out.push_str("# Definition coverage\n\n");
    out.push_str(&format!(
        "Generated by `cargo xtask corpus` from `coverage/definitions.json`; do not edit. Levels as in\n\
         the table below, measured against Prowlarr {} on the pinned definitions\n\
         (`rig/pins.env`). Each entry carries the SHA-1 of the definition file it was checked on.\n\n",
        record["prowlarr"].as_str().unwrap_or("?")
    ));
    out.push_str("| Level | Definitions |\n|---|---|\n");
    out.push_str(&format!("| all | {} |\n", defs.len()));
    out.push_str(&format!("| L0 loads in dredgr | {} |\n", count(&|d| d["level"] != "none")));
    out.push_str(&format!("| L0, search flow runs it | {} |\n", count(&|d| d["search_flow"] == true)));
    out.push_str(&format!(
        "| L1 caps equal Prowlarr's | {} |\n",
        count(&|d| matches!(d["level"].as_str(), Some("L1" | "L2" | "L3")))
    ));
    out.push_str(&format!(
        "| L2 requests equal Prowlarr's | {} |\n",
        count(&|d| d["level"] == "L2" || d["level"] == "L3")
    ));
    out.push_str(&format!(
        "| L3 feed items of a generated page equal Prowlarr's | {} |\n",
        count(&|d| d["level"] == "L3")
    ));
    out.push_str(&format!(
        "| with a download block: its grab on that page equals Prowlarr's | {} of {} |\n\n",
        count(&|d| d["level"] == "L3" && d["grab"] == "equal"),
        count(&|d| !d["grab"].is_null())
    ));
    out.push_str("## Not at the top level, and why\n\n| Definition | Level | Kind | Login | Stopped by |\n|---|---|---|---|---|\n");
    for d in defs.iter().filter(|d| !d["stopped_by"].is_null()) {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            d["id"].as_str().unwrap_or("?"),
            d["level"].as_str().unwrap_or("?"),
            d["kind"].as_str().unwrap_or("-"),
            d["login"].as_str().unwrap_or("-"),
            d["stopped_by"].as_str().unwrap_or("").replace('|', "\\|"),
        ));
    }
    out.push_str("\n## Download blocks without a compared grab\n\n| Definition | Level | Grab |\n|---|---|---|\n");
    for d in defs.iter().filter(|d| d["grab"].is_string() && !(d["level"] == "L3" && d["grab"] == "equal")) {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            d["id"].as_str().unwrap_or("?"),
            d["level"].as_str().unwrap_or("?"),
            d["grab"].as_str().unwrap_or("").replace('|', "\\|")
        ));
    }
    out.push_str("\n## Search flow not yet able to run\n\n| Needs | Definitions |\n|---|---|\n");
    let mut needs: BTreeMap<&str, usize> = BTreeMap::new();
    for d in defs {
        if let Some(why) = d["search_flow"].as_str() {
            *needs.entry(why).or_default() += 1;
        }
    }
    let mut needs: Vec<(&str, usize)> = needs.into_iter().collect();
    needs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (why, n) in needs {
        out.push_str(&format!("| {why} | {n} |\n"));
    }
    out
}

/// Definitions asked at once in L2 and L3 (`CORPUS_THREADS` to change it): each
/// definition's chain is bound by Prowlarr's 2 s spacing of requests to one indexer, not by its
/// CPU.
const THREADS: usize = 96;

/// How long a definition holds a thread in L2, in requests to its site (each one spaced 2 s by
/// Prowlarr): what its L2 cases sent in its record (read even when not reused), else its
/// cases times `UNRECORDED_PER_CASE`, so one without a record starts early.
fn l2_chain(e: &Entry, golden: &Path) -> usize {
    let recorded = match &e.recorded {
        Some((_, search)) => search.clone(),
        None => read_record(golden, &e.src.id).and_then(|(_, search)| search),
    };
    recorded.as_ref().and_then(recorded_chain).unwrap_or_else(|| {
        let c = e.compiled.as_ref().expect("compiled");
        corpus_search::cases(&c.definition, &c.categories).len() * UNRECORDED_PER_CASE
    })
}

/// Requests per case assumed for a definition without a record: more than any recorded one sent
/// on average (`unrecorded_definitions_rank_above_recorded_ones`).
const UNRECORDED_PER_CASE: usize = 5;

/// The requests a record's L2 cases sent (L3 and grab cases left out); none if it sent none.
fn recorded_chain(search: &Value) -> Option<usize> {
    let cases = search["cases"].as_array()?;
    let n: usize = cases
        .iter()
        .filter(|c| !matches!(c["case"].as_str(), Some("l3-rss" | "grab")))
        .map(|c| c["upstream"].as_array().map_or(0, Vec::len))
        .sum();
    (n > 0).then_some(n)
}

/// The order to run chains in: longest first, ties in the given order.
fn longest_first(chains: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..chains.len()).collect();
    order.sort_by_key(|&k| std::cmp::Reverse(chains[k]));
    order
}

/// Whether L2 runs a definition: in Prowlarr with equal caps, runnable by the search flow, and
/// with no login, a cookie one, or a `get`, `post` or `form` one whose site could be set up.
fn l2_scope(e: &Entry) -> bool {
    let Some(c) = &e.compiled else { return false };
    let login = match login_of(&c.definition).as_str() {
        "none" | "cookie" => true,
        "get" | "post" | "form" => matches!(e.login_site, Some(Ok(_))),
        _ => false,
    };
    matches!(e.l1, Some(Ok(_))) && c.unsupported().is_none() && login
}

/// The definition's mock site: the page without rows for every request, answers recorded (the
/// golden keeps those other than the page), plus a login's session and routes. The configuration
/// as `put` sends it (`PUT <path>\n<body>`), which the digests cover.
fn site_config(e: &Entry, page: &Page, login: Option<&Value>) -> String {
    let kind = if kind_of(&e.compiled.as_ref().expect("compiled").definition) == "json" { "json" } else { "html" };
    let mut cfg = json!({"kind": kind, "total": 0, "host": e.host, "record": true, "fallback": page.to_mock()});
    if let Some(extra) = login {
        cfg["session"] = extra["session"].clone();
        cfg["routes"] = extra["routes"].clone();
    }
    format!("PUT /__mock/sites/corpus-{}\n{cfg}", e.src.id)
}

/// A site configuration of `site_config` with more routes after its own.
fn with_routes(sent: &str, routes: Vec<Value>) -> String {
    let (line, body) = sent.split_once('\n').expect("a site configuration");
    let mut cfg: Value = serde_json::from_str(body).expect("site json");
    let mut all = cfg["routes"].as_array().cloned().unwrap_or_default();
    all.extend(routes);
    cfg["routes"] = json!(all);
    format!("{line}\n{cfg}")
}

/// A mock site configuration of `site_config` sent to the mock.
fn put(sent: &str) {
    let (line, body) = sent.split_once('\n').expect("a site configuration");
    let path = line.strip_prefix("PUT ").expect("a PUT");
    let r = mock("PUT", path, Some(body));
    assert_eq!(r.status, 200, "mock rejected {path}: {}", r.body);
}

/// The answer of the search Prowlarr failed, shortened.
fn prowlarr_failure(g: &Value) -> String {
    let last = g["cases"].as_array().and_then(|c| c.last());
    let error = last.and_then(|c| c["error"].as_str()).unwrap_or("");
    let description = error.split("description=\"").nth(1).and_then(|d| d.split('"').next()).unwrap_or(error);
    format!(
        "{} ({}): {:.160}",
        last.and_then(|c| c["case"].as_str()).unwrap_or("?"),
        last.map_or(json!(null), |c| c["status"].clone()),
        description
    )
}

/// A difference line without the case and the values, to group definitions by kind.
fn l2_kind(line: &str) -> String {
    let what = line.split_once(": ").map_or(line, |(_, rest)| rest);
    what.split(" prowlarr ")
        .next()
        .unwrap_or(what)
        .split(" Prowlarr ")
        .next()
        .unwrap_or(what)
        .chars()
        .take(80)
        .collect()
}

/// The golden directory of the corpus run, for the replay tests.
pub(crate) fn golden_dir() -> PathBuf {
    rig::root().join(format!("verify/golden/prowlarr-{}/corpus", rig::pin("PROWLARR_VERSION")))
}

#[cfg(test)]
mod replay {
    use super::*;

    #[test]
    fn links_rewrite_only_the_top_level_list() {
        let text = "id: x\nlinks:\n  # a comment\n  - https://a.example/\n\n  - https://b.example/\nlegacylinks:\n  - https://c.example/\ncaps: {}\n";
        assert_eq!(
            rewrite_links(text, "http://127.10.0.1:18100/").unwrap(),
            "id: x\nlinks:\n  - http://127.10.0.1:18100/\nlegacylinks:\n  - https://c.example/\ncaps: {}\n"
        );
        assert!(rewrite_links("id: x\n", "http://h/").is_none());
    }

    /// Every upstream definition gets an address of its own, the same whichever others exist
    /// (the recorded answers name it).
    #[test]
    fn hosts_are_distinct_and_stable() {
        let all = corpus_sources();
        let ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
        let h = hosts(ids.iter().copied());
        assert_eq!(h.len(), ids.len());
        let distinct: std::collections::HashSet<&String> = h.values().collect();
        assert_eq!(distinct.len(), ids.len(), "two definitions share a mock host");
        for host in h.values() {
            let octets: Vec<u32> = host.split('.').map(|o| o.parse().expect("octet")).collect();
            assert!(octets[..2] == [127, 10] && octets[2] <= 255 && (1..=254).contains(&octets[3]), "{host}");
        }
        let more = hosts(ids.iter().copied().chain(["aaa-a-new-one", "zzz-another"]));
        let fewer = hosts(ids.iter().copied().skip(1));
        for id in &ids {
            assert_eq!(more[*id], h[*id], "{id} moved when definitions were added");
        }
        for id in &ids[1..] {
            assert_eq!(fewer[*id], h[*id], "{id} moved when a definition was removed");
        }
        let slot = |id: &str| {
            let d = dredgr_engine::sha1::sha1(id.as_bytes());
            u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % HOST_SLOTS
        };
        let (a, b) = (0..)
            .map(|n| format!("x{n}"))
            .find_map(|a| (0..200_000).map(|n| format!("y{n}")).find(|b| slot(b) == slot(&a)).map(|b| (a, b)))
            .unwrap();
        let pair = hosts([a.as_str(), b.as_str()]);
        let as_slot = |h: &str| {
            let o: Vec<u32> = h.split('.').map(|o| o.parse().unwrap()).collect();
            o[2] * 254 + o[3] - 1
        };
        assert_eq!(as_slot(&pair[&a]), slot(&a));
        assert_eq!(
            as_slot(&pair[&b]),
            (slot(&a) + 1) % HOST_SLOTS,
            "the later id of two on one address takes the next one"
        );
    }

    /// L2 runs the longest chains first: a record's chain is its L2 cases' requests,
    /// and the order keeps ties as given.
    #[test]
    fn longest_chains_run_first() {
        let g = json!({"cases": [
            {"case": "rss", "upstream": [{}, {}, {}]},
            {"case": "keyword", "upstream": [{}]},
            {"case": "l3-rss", "upstream": [{}, {}]},
            {"case": "grab", "upstream": [{}]},
        ]});
        assert_eq!(recorded_chain(&g), Some(4));
        assert_eq!(recorded_chain(&json!({"cases": [{"case": "rss", "upstream": []}]})), None);
        assert_eq!(recorded_chain(&json!({})), None);
        assert_eq!(longest_first(&[3, 9, 1, 9, 4]), vec![1, 3, 4, 0, 2]);
    }

    /// A definition without a record is put at `UNRECORDED_PER_CASE` requests a case, more
    /// than any committed record sent a case on average, so it never waits behind shorter ones.
    #[test]
    fn unrecorded_definitions_rank_above_recorded_ones() {
        let golden = golden_dir();
        let mut checked = 0;
        for src in corpus_sources() {
            let Some((_, Some(search))) = read_record(&golden, &src.id) else { continue };
            let Some(chain) = recorded_chain(&search) else { continue };
            let cases = search["cases"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| !matches!(c["case"].as_str(), Some("l3-rss" | "grab")))
                .count();
            assert!(chain < cases * UNRECORDED_PER_CASE, "{}: {chain} requests in {cases} cases", src.id);
            checked += 1;
        }
        assert!(checked > 500, "only {checked} records read");
    }

    /// The spot check passes what two asks of the same inputs may differ in, and finds
    /// anything else.
    #[test]
    fn spot_check_masks_only_the_clock_links_and_ids() {
        let feed = |id: u32, link: &str, date: &str, size: u32| {
            format!(
                "<prowlarrindexer id=\"{id}\" type=\"public\">corpus x</prowlarrindexer>\n<pubDate>{date}</pubDate>\n<size>{size}</size>\n<link>http://127.0.0.1:9696/{id}/download?apikey={{APIKEY}}&amp;link={link}&amp;file=A</link>"
            )
        };
        let doc = |now: i64, id: u32, link: &str, date: &str, size: u32, till: &str| {
            json!({"now": now, "inputs": "a", "indexer": {"id": id, "name": "corpus x"}, "cases": [
                {"case": "rss", "error": format!("Indexer is disabled till {till} due to recent failures."), "upstream": []},
                {"case": "l3-rss", "now": now, "asked": now - 1, "feed": feed(id, link, date, size)},
            ]})
        };
        let a = doc(100, 3, "MzRo+/A=", "Wed, 15 Jul 2026 00:00:00 +0200", 7, "11/15/2026 21:04:38");
        let b = doc(900, 12, "Zm9v_-b%3D", "Wed, 15 Jul 2026 00:13:20 +0200", 7, "11/15/2026 22:02:34");
        let mut out = Vec::new();
        first_difference_in(&normalized(&a), &normalized(&b), "search.json", &mut out);
        assert!(out.is_empty(), "{out:?}");
        let c = doc(100, 3, "MzRo+/A=", "Wed, 15 Jul 2026 00:00:00 +0200", 8, "11/15/2026 21:04:38");
        first_difference_in(&normalized(&a), &normalized(&c), "search.json", &mut out);
        assert_eq!(
            out,
            vec!["search.json.cases[1].feed line 3: recorded \"<size>7</size>\" | now \"<size>8</size>\"".to_string()]
        );
        let mut d = a.clone();
        d["indexer"]["name"] = json!("corpus y");
        out.clear();
        first_difference_in(&normalized(&a), &normalized(&d), "search.json", &mut out);
        assert_eq!(out.len(), 1, "a different indexer name is a difference");
    }

    #[test]
    fn hosts_in_paths_become_the_site_link() {
        let text = "search:\n  paths:\n    - path: \"https://{{ .Config.apiurl }}/api/v2/x.json\"\n  path: https://api.pte.nu/api/v3/users/me\n    - path: browse.php\n";
        assert_eq!(
            rewrite_hosts(text, "http://127.10.0.1:18100/"),
            "search:\n  paths:\n    - path: \"http://127.10.0.1:18100/api/v2/x.json\"\n  path: http://127.10.0.1:18100/api/v3/users/me\n    - path: browse.php\n"
        );
    }

    /// Prowlarr's caps for every corpus definition (`cargo xtask corpus`) against dredgr's writer,
    /// on the definition file they were recorded with.
    #[test]
    fn corpus_caps_equal_prowlarrs() {
        let dir = golden_dir();
        let Ok(read) = std::fs::read_dir(&dir) else {
            panic!("{} is missing: run `cargo xtask corpus`", dir.display());
        };
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let mut failures = Vec::new();
        let mut n = 0;
        for entry in read {
            let path = entry.expect("entry").path().join("caps.json");
            let g: Value = serde_json::from_str(
                &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
            )
            .expect("json");
            let id = g["definition"].as_str().expect("definition");
            let Some(src) = sources.get(id) else {
                failures.push(format!(
                    "{id}: no such definition in vendor/ (definitions pin changed? rerun `cargo xtask corpus`)"
                ));
                continue;
            };
            if g["sha1"] != src.sha1.as_str() {
                failures
                    .push(format!("{id}: the definition changed since it was recorded (rerun `cargo xtask corpus`)"));
                continue;
            }
            if g["status"] != 200 {
                continue;
            }
            let compiled = match CompiledDefinition::compile(&src.text) {
                Ok(c) => c,
                Err(d) => {
                    failures.push(format!("{id}: does not load: {:?}", d.first()));
                    continue;
                }
            };
            let ours = dredgr_caps(&compiled);
            let theirs = g["body"].as_str().expect("body");
            if let Err(why) = caps_compare(theirs, &ours) {
                failures.push(format!("{id}: {why}"));
            }
            n += 1;
        }
        assert!(n > 400, "only {n} corpus caps documents in {}", dir.display());
        assert!(
            failures.is_empty(),
            "{} of {n} corpus caps documents differ:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// The L3 page of every JSON definition in L2, generated and checked against dredgr's engine
    /// locally (no rig): which definitions the generator satisfies, and in how many tries.
    /// `cargo test -p xtask json_pages_dry_run -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn json_pages_dry_run() {
        pages_dry_run("json");
    }

    /// The same for HTML definitions (`CORPUS_ONLY=a,b` prints their pages; `CORPUS_FROM=<dir>`
    /// reads a `CORPUS_DUMP` directory instead of the goldens).
    /// `cargo test -p xtask html_pages_dry_run -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn html_pages_dry_run() {
        pages_dry_run("html");
    }

    /// The same for XML definitions.
    /// `cargo test -p xtask xml_pages_dry_run -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn xml_pages_dry_run() {
        pages_dry_run("xml");
    }

    fn pages_dry_run(kind: &str) {
        let dir = golden_dir();
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let only: Option<Vec<String>> =
            std::env::var("CORPUS_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
        let (mut ok, mut failed) = (0, Vec::new());
        // `CORPUS_FROM=<dir>`: the `<id>.search.json` documents of a `CORPUS_DUMP` run instead.
        let from = std::env::var("CORPUS_FROM").ok();
        let mut entries: Vec<_> = std::fs::read_dir(from.as_deref().map_or(dir.as_path(), Path::new))
            .expect("goldens")
            .map(|e| e.expect("entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if from.is_some() && !path.to_string_lossy().ends_with(".search.json") {
                continue;
            }
            let file = if from.is_some() { path.clone() } else { path.join("search.json") };
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            let g: Value = serde_json::from_str(&text).expect("json");
            let id = g["definition"].as_str().expect("definition");
            if only.as_ref().is_some_and(|o| !o.iter().any(|x| x == id)) {
                continue;
            }
            let src = &sources[id];
            let url = g["url"].as_str().expect("url");
            let compiled = CompiledDefinition::compile(&rewrite_hosts(&src.text, url)).expect("loads");
            let own = match kind_of(&compiled.definition) {
                k @ ("json" | "xml") => k,
                _ => "html",
            };
            if own != kind {
                continue;
            }
            let config = corpus_search::config_of(&g, &compiled);
            let mut check = |page: &corpus_search::Page| {
                corpus_search::first_case_on(&g, &compiled, page, &crate::compare::CentralEurope)
            };
            let r = match kind {
                "json" => {
                    crate::corpus_pages::json_page(&compiled.definition, &compiled.categories, &config, url, &mut check)
                }
                "xml" => {
                    crate::corpus_html::xml_page(&compiled.definition, &compiled.categories, &config, url, &mut check)
                }
                _ => {
                    crate::corpus_html::html_page(&compiled.definition, &compiled.categories, &config, url, &mut check)
                }
            };
            match r {
                Ok(p) => {
                    ok += 1;
                    if only.is_some() {
                        println!("{id}: {} rows, {} tries\n{}", p.rows, p.tries, String::from_utf8_lossy(&p.page.body));
                    } else if p.tries > 1 || p.rows < p.planned {
                        println!("{id}: {} of {} rows, {} tries", p.rows, p.planned, p.tries);
                    }
                }
                Err(why) => failed.push(format!("{id}: {why}")),
            }
        }
        println!("generated: {ok}; not: {}", failed.len());
        for f in &failed {
            println!("  {f}");
        }
    }

    /// The grab page of every definition with a download block whose record has an L3 case,
    /// generated and grabbed by dredgr's engine locally (`corpus_grab`), no rig:
    /// `cargo test -p xtask grab_pages_dry_run -- --ignored --nocapture` (`CORPUS_ONLY=a,b`: those,
    /// with their routes).
    #[test]
    #[ignore]
    fn grab_pages_dry_run() {
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let only: Option<Vec<String>> =
            std::env::var("CORPUS_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
        let (mut ok, mut failed) = (0, Vec::new());
        for (id, src) in &sources {
            if only.as_ref().is_some_and(|o| !o.contains(id)) {
                continue;
            }
            let Some((_, Some(g))) = read_record(&golden_dir(), id) else { continue };
            let url = g["url"].as_str().expect("url").to_string();
            let compiled = CompiledDefinition::compile(&rewrite_hosts(&src.text, &url)).expect("loads");
            if compiled.definition.download.is_none() {
                continue;
            }
            let (g, l3) = without_l3(g);
            let Some(case) = l3.and_then(|r| r.cases.into_iter().next()) else {
                failed.push(format!("{id}: no L3 case"));
                continue;
            };
            let page = corpus_search::Page::from_json(&case["page"]);
            match plan_grab(&g, &compiled, &page, case["now"].as_i64().expect("now"), &crate::compare::CentralEurope) {
                Ok(p) => {
                    ok += 1;
                    println!("{id}: item {} {} -> {}", p.item, p.link, p.expect);
                    if only.is_some() {
                        for r in &p.routes {
                            println!(
                                "  {} {}?{}\n{:.2000}",
                                r["method"],
                                r["path"],
                                r["query"],
                                r["body"].as_str().unwrap_or("")
                            );
                        }
                    }
                }
                Err(why) => failed.push(format!("{id}: {why}")),
            }
        }
        println!("planned: {ok}; not: {}", failed.len());
        for f in &failed {
            println!("  {f}");
        }
    }

    /// A grab case is compared, not only replayed: a recorded magnet or file that dredgr
    /// does not get, or a request Prowlarr never sent, is a difference.
    #[test]
    fn grab_cases_catch_a_different_grab() {
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let zone = crate::compare::CentralEurope;
        for (id, change) in [("0magnet", "magnet"), ("dimeadozen", "file"), ("dimeadozen", "request")] {
            let (_, g) = read_record(&golden_dir(), id).expect("a record");
            let mut g = g.expect("search.json");
            let url = g["url"].as_str().expect("url").to_string();
            let compiled = CompiledDefinition::compile(&rewrite_hosts(&sources[id].text, &url)).expect("loads");
            assert_eq!(corpus_search::replay(&g, &compiled, &zone), Ok(true), "{id} as recorded");
            let grab =
                g["cases"].as_array_mut().unwrap().iter_mut().find(|c| c["case"] == "grab").expect("a grab case");
            match change {
                "magnet" => {
                    grab["answer"]["location"] =
                        json!(grab["answer"]["location"].as_str().expect("a magnet").replace("&tr=", "&x=1&tr="))
                }
                "file" => grab["answer"]["torrent"] = json!(false),
                _ => {
                    let up = grab["upstream"].as_array_mut().unwrap();
                    assert!(up.len() >= 2, "{id}: page and file");
                    up.remove(0);
                }
            }
            let r = corpus_search::replay(&g, &compiled, &zone);
            assert!(matches!(&r, Err(d) if d.iter().any(|l| l.starts_with("grab"))), "{id} {change}: {r:?}");
        }
    }

    /// dredgr's releases for the L3 page of the definitions in `CORPUS_ONLY`, as the golden (or a
    /// `CORPUS_DUMP` copy, `CORPUS_FROM=<dir>`) records it: title, guid, categories, date, size.
    /// `CORPUS_ONLY=a,b cargo test -p xtask l3_releases -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn l3_releases() {
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let only: Vec<String> =
            std::env::var("CORPUS_ONLY").expect("CORPUS_ONLY").split(',').map(str::to_string).collect();
        for id in only {
            let path = match std::env::var("CORPUS_FROM") {
                Ok(dir) => Path::new(&dir).join(format!("{id}.search.json")),
                Err(_) => golden_dir().join(&id).join("search.json"),
            };
            let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).expect("json");
            let url = g["url"].as_str().expect("url");
            let compiled = CompiledDefinition::compile(&rewrite_hosts(&sources[&id].text, url)).expect("loads");
            let case = g["cases"].as_array().expect("cases").last().expect("a case").clone();
            let page = corpus_search::Page::from_json(&case["page"]);
            let pairs = |v: &Value| -> Vec<(String, String)> {
                v.as_array()
                    .expect("pairs")
                    .iter()
                    .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
                    .collect()
            };
            let upstream = case["upstream"].as_array().expect("upstream");
            let (_, outcome) = corpus_search::dredgr_case(
                &compiled,
                url,
                &pairs(&g["settings"]),
                &pairs(&case["params"]),
                &page,
                case["now"].as_i64().expect("now"),
                &crate::compare::CentralEurope,
                &mut dredgr_engine::login::Session::new(),
                upstream,
            );
            println!("== {id}");
            match outcome {
                Ok(o) => {
                    for r in o.releases.to_vec() {
                        println!(
                            "  {} | {:?} | {:?} | {:?} | {:?}",
                            r.title,
                            r.download.as_deref().or(r.magnet.as_deref()).or(r.details.as_deref()),
                            r.categories,
                            r.published,
                            r.size
                        );
                    }
                }
                Err(e) => println!("  failed: {e}"),
            }
        }
    }

    /// The requests Prowlarr sent for every corpus definition in L2 (`cargo xtask corpus`) against
    /// the ones dredgr's engine sends for the same queries and pages, and the outcomes.
    #[test]
    fn corpus_requests_equal_prowlarrs() {
        let dir = golden_dir();
        let sources: BTreeMap<String, Source> = corpus_sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let mut failures = Vec::new();
        let mut answers = crate::feeds::Answers::new("corpus");
        let mut n = 0;
        for entry in
            std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e} (run `cargo xtask corpus`)", dir.display()))
        {
            let path = entry.expect("entry").path().join("search.json");
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let g: Value = serde_json::from_str(&text).expect("json");
            let id = g["definition"].as_str().expect("definition");
            let Some(src) = sources.get(id).filter(|s| g["sha1"] == s.sha1.as_str()) else {
                failures
                    .push(format!("{id}: the definition changed since it was recorded (rerun `cargo xtask corpus`)"));
                continue;
            };
            let compiled = CompiledDefinition::compile(&rewrite_hosts(&src.text, g["url"].as_str().expect("url")))
                .unwrap_or_else(|d| panic!("{id} does not load: {:?}", d.first()));
            let indexer = dredgr_server::torznab::FeedIndexer {
                // Absent where Prowlarr refused the add.
                id: g["indexer"]["id"].as_u64().unwrap_or(0) as u32,
                name: g["indexer"]["name"].as_str().unwrap_or(id),
                privacy: compiled.definition.privacy,
                protocol: dredgr_engine::newznab::Protocol::Torrent,
            };
            let site_base = g["url"].as_str().expect("url");
            let mut seen = |case: &str, outcome: &Result<_, dredgr_engine::search::SearchError>| {
                let error = outcome.as_ref().err().map(ToString::to_string);
                answers.feed(
                    &format!("{id}/{case}"),
                    &indexer,
                    site_base,
                    false,
                    outcome
                        .as_ref()
                        .map(|o: &dredgr_engine::search::Outcome| &o.releases)
                        .map_err(|_| error.as_deref().unwrap_or_default()),
                    &crate::compare::CentralEurope,
                );
            };
            if let Err(d) = corpus_search::replay_seen(&g, &compiled, &crate::compare::CentralEurope, &mut seen) {
                failures.extend(d.into_iter().map(|line| format!("{id}: {line}")));
            }
            n += 1;
        }
        assert!(n > 150, "only {n} corpus request records in {}", dir.display());
        failures.extend(answers.check(failures.is_empty()));
        assert!(
            failures.is_empty(),
            "{} difference(s) in {n} corpus request records:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}
