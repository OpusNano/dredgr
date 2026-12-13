//! Recordings run from a scenario: the steps sent to the pinned Prowlarr and its mock sites,
//! stored in the golden they write (its `scenario` key), so that re-recording a topic reads its
//! steps from its own golden instead of from code.
//!
//! A scenario is a JSON object:
//! - `sites`: named mock site configurations (`PUT /__mock/sites/<site>`). An object
//!   `{"$page": "<file>", "$base": "<prefix>"}` inside one is the text of `rig/pages/<file>` with
//!   `<prefix>` replaced by the site's own address; `"extends": "<name>"` starts from another
//!   configuration and replaces its top-level keys.
//! - `doc`: fields copied into the golden as they are (strings with `{mock}` expanded).
//! - `run`: the steps, in order; each is an object whose `do` names it (see [`Run::step`]).
//! - `real` (optional): the golden a recording in real time writes; without it the scenario
//!   runs only on the stepped clock.
//! - `clock_offset` (optional, `true`): the golden records how far the stepped clock moved.
//!
//! In paths and bodies, `{id}` is the id of the indexer the step acts on, `{id:<name>}` that of
//! the indexer named `<name>`, `{mock}` the mock's address. A recording whose Prowlarr answers
//! otherwise than a step requires (an indexer not added, a change accepted that the scenario
//! expects refused) panics instead of writing the golden.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, local_offset, mock, scrub_key};
use crate::compare_ladder::{status_of, unix, upstream as upstream_since};
use crate::compare_options::{TORRENT, item_links};
use crate::compare_sync::set_field;
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for the requests and status writes it
/// makes after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// `cargo xt compare <topic> [<variant>] [real] [--scenario <file>]`: records the golden of
/// `variants` (word, golden path under `verify/golden/prowlarr-<pin>/`; the word `""` is the
/// default) from the scenario stored in it, or from `<file>` to change it.
pub fn run_topic(topic: &str, variants: &[(&str, &str)]) -> bool {
    rig::ensure_contained();
    let mut words: Vec<String> = std::env::args().skip(3).collect();
    let from = words.iter().position(|w| w == "--scenario").map(|i| {
        words.remove(i);
        if i < words.len() { words.remove(i) } else { String::new() }
    });
    let real = words.iter().any(|w| w == "real");
    words.retain(|w| w != "real");
    let word = words.first().map_or("", String::as_str);
    let Some(&(_, golden)) = variants.iter().find(|(w, _)| *w == word).filter(|_| words.len() <= 1) else {
        let valid: Vec<_> = variants.iter().map(|(w, _)| *w).filter(|w| !w.is_empty()).collect();
        eprintln!("compare {topic}: unknown words {words:?} (variants {valid:?}, real, --scenario <file>)");
        return false;
    };
    let scenario = match &from {
        Some(file) => read(file),
        None => crate::compare::golden_json(golden, topic)["scenario"].clone(),
    };
    assert!(scenario["run"].is_array(), "{golden} holds no scenario: record it with --scenario <file>");
    let out = if real {
        match scenario["real"].as_str() {
            Some(file) => file.to_string(),
            None => {
                eprintln!("compare {topic} {word}: this scenario runs on the stepped clock only");
                return false;
            }
        }
    } else {
        golden.to_string()
    };
    record(&scenario, &out, !real);
    true
}

/// The scenario `cargo xt compare <topic> [--scenario <file>]` records: `<file>`'s, else the one
/// stored in the golden `golden`. `None`, after saying why, for any other words.
pub fn stored(topic: &str, golden: &str) -> Option<Value> {
    let words: Vec<String> = std::env::args().skip(3).collect();
    let scenario = match words.as_slice() {
        [] => crate::compare::golden_json(golden, topic)["scenario"].clone(),
        [flag, file] if flag == "--scenario" => read(file),
        _ => {
            eprintln!("compare {topic}: unknown words {words:?} (--scenario <file>)");
            return None;
        }
    };
    assert!(scenario.is_object(), "{golden} holds no scenario: record it with --scenario <file>");
    Some(scenario)
}

fn read(file: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}")))
        .unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// Runs `scenario` against a fresh Prowlarr and writes the golden `out`.
pub fn record(scenario: &Value, out: &str, stepped: bool) {
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let path = rig::root().join(format!("verify/golden/prowlarr-{version}/{out}"));
    std::fs::create_dir_all(path.parent().expect("golden dir")).expect("golden dir");
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("scenario");
    let data = rig::run_dir().join(format!("prowlarr-{stem}"));
    let _ = std::fs::remove_dir_all(&data);
    let clock = stepped.then(|| rig::Clock::new(&data));
    let prowlarr = rig::start_prowlarr_clocked(&data, clock.as_ref());
    let up = Instant::now();
    eprintln!("Prowlarr {} is up{}", prowlarr.version, if stepped { " on the stepped clock" } else { "" });
    let mut doc = json!({"prowlarr": version, "clock": if stepped { "stepped" } else { "real" }});
    let mut run = Run {
        scenario,
        key: prowlarr.key.clone(),
        prowlarr,
        data,
        clock,
        up,
        t0: 0,
        schema: Vec::new(),
        indexers: BTreeMap::new(),
        current: String::new(),
        links: BTreeMap::new(),
        steps: Vec::new(),
        doc: Map::new(),
    };
    run.t0 = run.now();
    for step in scenario["run"].as_array().expect("run") {
        run.step(step);
    }
    run.prowlarr.proc.stop();
    for (k, v) in scenario["doc"].as_object().into_iter().flatten() {
        doc[k] = v.as_str().map_or_else(|| v.clone(), |s| json!(expand_mock(s)));
    }
    for (k, v) in std::mem::take(&mut run.doc) {
        doc[k] = v;
    }
    if !run.steps.is_empty() {
        doc["steps"] = json!(run.steps);
    }
    if let (Some(clock), true) = (&run.clock, scenario["clock_offset"] == true) {
        doc["clock_offset_s"] = json!(clock.offset());
    }
    doc["scenario"] = scenario.clone();
    std::fs::write(&path, serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    println!("\nreal time {} s; Prowlarr's answers are in {}", up.elapsed().as_secs(), path.display());
}

/// Replaces every `{"$page": "<file>"}` in `v` by the text of `rig/pages/<file>`, with its
/// `"$base"` prefix replaced by `base` and its `"$prefix"` put before it.
pub(crate) fn pages(v: &mut Value, base: &str) {
    match v {
        Value::Object(o) if o.contains_key("$page") => {
            let mut text = crate::compare_newznab::page(o["$page"].as_str().expect("$page"));
            if let Some(prefix) = o.get("$base").and_then(Value::as_str) {
                text = text.replace(prefix, base);
            }
            *v = json!(format!("{}{text}", o.get("$prefix").and_then(Value::as_str).unwrap_or("")));
        }
        Value::Object(o) => o.values_mut().for_each(|v| pages(v, base)),
        Value::Array(a) => a.iter_mut().for_each(|v| pages(v, base)),
        _ => {}
    }
}

/// The scenario's site configuration `name` for the mock site `site`, pages read and placed on
/// its address.
pub(crate) fn site_config(scenario: &Value, name: &str, site: &str) -> Value {
    let mut cfg = scenario["sites"][name].clone();
    assert!(cfg.is_object(), "no site configuration {name:?}");
    if let Some(parent) = cfg.as_object_mut().expect("object").remove("extends") {
        let mut base = site_config(scenario, parent.as_str().expect("extends names a configuration"), site);
        for (k, v) in cfg.as_object().expect("object") {
            base[k] = v.clone();
        }
        return base;
    }
    pages(&mut cfg, &expand_mock(&format!("{{mock}}/site/{site}/")));
    cfg
}

/// The mock site `site` given the scenario's configuration `config`.
pub(crate) fn put_site(scenario: &Value, site: &str, config: &str) {
    let cfg = site_config(scenario, config, site);
    let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&cfg.to_string()));
    assert_eq!(r.status, 200, "mock rejected site {site}: {}", r.body);
}

/// `s` with each `{id:<label>}` replaced by the `id` of the answer body `bodies` holds for the
/// step `<label>`, each `{max:<label>}` by the highest `id` in that answer's list and each
/// `{guid:<label>}` by the `guid` of its first item, each `{at:<label><pointer>}` by the value
/// at the JSON pointer `<pointer>` (`/0/path`) in it; a whole JSON string that is one reference
/// (`"{id:<label>}"`) becomes the bare value. Panics on a step without such an answer.
pub(crate) fn with_ids(s: &str, bodies: &BTreeMap<String, Value>) -> String {
    let mut out = s.to_string();
    for kind in ["id", "max", "guid", "at"] {
        while let Some(i) = out.find(&format!("{{{kind}:")) {
            let end = i + out[i..].find('}').expect("a reference ends with }");
            let reference = out[i..=end].to_string();
            let inner = &reference[kind.len() + 2..reference.len() - 1];
            let (label, pointer) =
                if kind == "at" { inner.split_at(inner.find('/').unwrap_or(inner.len())) } else { (inner, "") };
            let body = bodies.get(label).unwrap_or_else(|| panic!("{reference}: no step {label:?} before it"));
            let value = match kind {
                "id" => body.get("id").filter(|v| v.is_u64()).cloned(),
                "max" => body.as_array().and_then(|a| a.iter().filter_map(|t| t["id"].as_u64()).max()).map(Value::from),
                "guid" => body[0].get("guid").filter(|v| v.is_string()).cloned(),
                _ => body.pointer(pointer).cloned(),
            };
            let value = value.unwrap_or_else(|| panic!("{reference}: none in {body}"));
            let inline = value.as_str().map_or_else(|| value.to_string(), str::to_string);
            out = out.replace(&format!("\"{reference}\""), &value.to_string()).replace(&reference, &inline);
        }
    }
    out
}

pub(crate) fn expand_mock(s: &str) -> String {
    s.replace("{mock}", &format!("http://127.0.7.1:{}", rig::MOCK_PORT))
}

/// `s` cut at 1500 characters.
pub(crate) fn short(s: &str) -> String {
    s.chars().take(1500).collect()
}

/// A field of an indexer item (`fields[].value` by name).
fn field(item: &Value, name: &str) -> Value {
    item["fields"]
        .as_array()
        .and_then(|f| f.iter().find(|f| f["name"] == name))
        .map_or(Value::Null, |f| f["value"].clone())
}

/// The first local `hh:mm` at least 20 minutes after `now` (unix seconds).
fn next_local(now: i64, hh: i64, mm: i64) -> i64 {
    let offset = local_offset(now);
    let local = now + offset;
    let mut t = local.div_euclid(86_400) * 86_400 + hh * 3600 + mm * 60;
    while t < local + 20 * 60 {
        t += 86_400;
    }
    t - offset
}

struct Indexer {
    id: u64,
    item: Value,
    /// The site's address with a trailing `/`.
    base: String,
}

struct Run<'a> {
    scenario: &'a Value,
    key: String,
    prowlarr: rig::Prowlarr,
    data: PathBuf,
    /// `None`: real time.
    clock: Option<rig::Clock>,
    /// When Prowlarr first answered.
    up: Instant,
    /// Prowlarr's unix seconds the recorded times count from (the `t0` step).
    t0: i64,
    schema: Vec<Value>,
    indexers: BTreeMap<String, Indexer>,
    /// The indexer a step without `site` acts on: the last one added.
    current: String,
    /// Download links of a feed answer, kept under a name for later grabs.
    links: BTreeMap<String, Vec<Option<String>>>,
    steps: Vec<Value>,
    /// Fields the steps add to the golden.
    doc: Map<String, Value>,
}

/// One indexer's place in a `lanes` step.
struct Lane<'s> {
    site: String,
    steps: &'s [Value],
    next: usize,
    /// The mock log's sequence number after the last entry read.
    since: u64,
    out: Vec<Value>,
}

impl<'a> Run<'a> {
    /// Unix seconds as Prowlarr reads them.
    fn now(&self) -> i64 {
        self.clock.as_ref().map_or_else(dredgr_server::indexer::unix_now, rig::Clock::now)
    }

    fn at(&self) -> i64 {
        self.now() - self.t0
    }

    /// Step the clock, or wait in real time, until Prowlarr reads `t`.
    fn wait_until(&self, t: i64) {
        match &self.clock {
            Some(clock) => clock.advance_to(t),
            None => {
                let wait = t - self.now();
                if wait > 0 {
                    std::thread::sleep(Duration::from_secs(wait as u64));
                }
            }
        }
    }

    fn expand(&self, s: &str) -> String {
        let mut s = expand_mock(s);
        for (name, ix) in &self.indexers {
            s = s.replace(&format!("{{id:{name}}}"), &ix.id.to_string());
        }
        if let Some(ix) = self.indexers.get(&self.current) {
            s = s.replace("{id}", &ix.id.to_string());
        }
        s
    }

    fn site_of(&self, step: &Value) -> String {
        step["site"].as_str().map_or_else(|| self.current.clone(), str::to_string)
    }

    fn indexer(&self, site: &str) -> &Indexer {
        self.indexers.get(site).unwrap_or_else(|| panic!("no indexer {site:?} added before this step"))
    }

    /// A step's record; `at` (seconds after `t0`) added when it has none.
    fn push(&mut self, mut record: Value) {
        if record.get("at").is_none() {
            record["at"] = json!(self.at());
        }
        self.steps.push(record);
    }

    fn get(&self, path: &str) -> http::Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// The site's requests logged by the mock since its log was last cleared.
    fn upstream(&self, site: &str) -> Value {
        json!(crate::compare::upstream(site))
    }

    /// Runs one step. Every step but `site` without `label`, `clock` without `label`, `t0` and
    /// `lanes` adds a record with its `label` as `step`:
    /// - `t0`: `at` `"start"` (when Prowlarr first answered) or `"hh:mm"` (the next such local
    ///   time at least 20 min ahead; the golden gets `utc_offset_s`): the time recorded `at`
    ///   counts from.
    /// - `site`: `site` gets the configuration `config`.
    /// - `clock`: wait until `to` seconds after `t0`.
    /// - `add`: the generic `implementation` from Prowlarr's live schema, named `site`, on that
    ///   mock site, with `fields` (name: value) set; `force` saves without Prowlarr's test.
    /// - `feed`: GET `path` (the key added); `keep` names its download links for `grab`.
    /// - `grab`: GET the link `link` (`[<name>, <index>]` of a kept list).
    /// - `call`: an API call, `method` `path`, `body` `"item"` the indexer as saved.
    /// - `put`: the indexer saved with `fields` changed; `refused`: the same, Prowlarr must
    ///   answer 400 and the indexer stays as it was.
    /// - `health`: Prowlarr's health after `CheckHealth`, and the indexers' status.
    /// - `history`: Prowlarr's history, oldest first.
    /// - `restart`: Prowlarr stopped and started on the same data.
    /// - `lanes`: see [`Run::lanes`].
    fn step(&mut self, step: &'a Value) {
        let label = step["label"].as_str().unwrap_or("");
        match step["do"].as_str().unwrap_or_else(|| panic!("a step without `do`: {step}")) {
            "t0" => match step["at"].as_str().expect("t0 at") {
                "start" => self.t0 = self.now() - self.up.elapsed().as_secs() as i64,
                hhmm => {
                    let (h, m) = hhmm.split_once(':').expect("hh:mm");
                    self.t0 = next_local(self.now(), h.parse().expect("hh"), m.parse().expect("mm"));
                    self.doc.insert("utc_offset_s".into(), json!(local_offset(self.t0)));
                }
            },
            "site" => {
                let site = self.site_of(step);
                put_site(self.scenario, &site, step["config"].as_str().expect("config"));
                if !label.is_empty() {
                    self.push(json!({"step": label}));
                }
            }
            "clock" => {
                let to = step["to"].as_i64().expect("to");
                self.wait_until(self.t0 + to);
                if !label.is_empty() {
                    println!("--- {label}: clock at +{} s", self.at());
                    self.push(json!({"step": label, "to": to}));
                }
            }
            "add" => self.add(step),
            "feed" => self.feed(step),
            "grab" => self.grab(step),
            "call" => self.call(step),
            "put" => self.put(step),
            "refused" => self.refused(step),
            "health" => self.health(label),
            "history" => self.history(label),
            "restart" => {
                self.prowlarr.proc.stop();
                self.prowlarr = rig::start_prowlarr_clocked(&self.data, self.clock.as_ref());
                self.push(json!({"step": label}));
            }
            "lanes" => self.lanes(step["lanes"].as_array().expect("lanes")),
            other => panic!("unknown step {other:?}"),
        }
    }

    fn add(&mut self, step: &Value) {
        let site = step["site"].as_str().expect("add: site").to_string();
        if self.schema.is_empty() {
            self.schema =
                api(&self.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema");
        }
        let url = expand_mock(&format!("{{mock}}/site/{site}"));
        let mut item = crate::compare_newznab::generic_item(
            &self.schema,
            step["implementation"].as_str().expect("implementation"),
            &site,
            &url,
            step["api_key"].as_str(),
            step["additional"].as_str(),
        );
        for (name, value) in step["fields"].as_object().into_iter().flatten() {
            set_field(&mut item, name, value.clone());
        }
        let record = step["label"].as_str();
        if record.is_some() {
            mock("DELETE", "/__mock/log", None);
        }
        let path = if step["force"] == true { "/api/v1/indexer?forceSave=true" } else { "/api/v1/indexer" };
        let r = api(&self.key, "POST", path, Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site} failed: {} {:.600}", r.status, r.body);
        let item = r.json();
        let id = item["id"].as_u64().expect("id");
        self.indexers.insert(site.clone(), Indexer { id, item, base: format!("{url}/") });
        self.current = site.clone();
        if let Some(label) = record {
            std::thread::sleep(SETTLE);
            let up = self.upstream(&site);
            self.push(json!({"step": label, "upstream": up}));
        }
    }

    /// A feed request: status, headers, the body (key scrubbed) when it holds no items, the
    /// number of items, the site's requests.
    fn feed(&mut self, step: &Value) {
        let (label, site) = (step["label"].as_str().expect("label"), self.site_of(step));
        let path = self.expand(step["path"].as_str().expect("path"));
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let r = self.get(&path);
        let done = self.at();
        std::thread::sleep(SETTLE);
        let items = feed_items(&r.body);
        let mut answer = json!({"status": r.status, "headers": kept_headers(&r), "items": items.len(), "upstream": self.upstream(&site)});
        if items.is_empty() {
            answer["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        println!("--- {label} (+{at} s): {} {} items", r.status, items.len());
        self.push(json!({"step": label, "at": at, "done": done, "path": path, "answer": answer}));
        if let Some(name) = step["keep"].as_str() {
            self.links.insert(name.to_string(), item_links(&r.body));
        }
    }

    /// A grab of a download link handed out before: Prowlarr's answer and the site's requests.
    fn grab(&mut self, step: &Value) {
        let (label, site) = (step["label"].as_str().expect("label"), self.site_of(step));
        let (list, n) = (step["link"][0].as_str().expect("link list"), step["link"][1].as_u64().expect("link index"));
        let link = self.links.get(list).and_then(|l| l.get(n as usize).cloned().flatten());
        let link = link.unwrap_or_else(|| panic!("{label}: no link {n} in {list}"));
        let base = self.indexer(&site).base.clone();
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let r = http::get(&link, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
        let done = self.at();
        std::thread::sleep(SETTLE);
        let location = r.header("location").map(|l| l.replace(&base, "{SITE}/"));
        let body = if r.status == 200 && r.body == TORRENT {
            "the torrent file".to_string()
        } else {
            short(&scrub_key(&r.body, &self.key))
        };
        let grab = json!({"status": r.status, "headers": kept_headers(&r), "location": location, "body": body, "upstream": self.upstream(&site)});
        println!("--- {label} (+{at} s): {} {}", r.status, location.as_deref().unwrap_or(""));
        let path = link.split_once("9696").map_or(link.as_str(), |(_, p)| p).replace(&self.key, "{APIKEY}");
        self.push(json!({"step": label, "at": at, "done": done, "link": path, "grab": grab}));
    }

    fn call(&mut self, step: &Value) {
        let (label, site) = (step["label"].as_str().expect("label"), self.site_of(step));
        let path = self.expand(step["path"].as_str().expect("path"));
        let body = match &step["body"] {
            Value::Null => None,
            Value::String(s) if s == "item" => Some(self.indexer(&site).item.to_string()),
            other => Some(self.expand(&other.to_string())),
        };
        mock("DELETE", "/__mock/log", None);
        let at = self.at();
        let r = api(&self.key, step["method"].as_str().expect("method"), &path, body.as_deref());
        std::thread::sleep(SETTLE);
        let answer = json!({"status": r.status, "body": short(&scrub_key(&r.body, &self.key)), "upstream": self.upstream(&site)});
        println!("--- {label} (+{at} s): {} {:.200}", r.status, r.body);
        self.push(json!({"step": label, "at": at, "path": path, "answer": answer}));
    }

    /// The indexer's item with the step's `fields` set, and Prowlarr's answer to saving it.
    fn save(&self, step: &Value) -> (String, http::Reply) {
        let site = self.site_of(step);
        let ix = self.indexer(&site);
        let mut item = ix.item.clone();
        for (name, value) in step["fields"].as_object().expect("fields") {
            set_field(&mut item, name, value.clone());
        }
        let r = api(&self.key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", ix.id), Some(&item.to_string()));
        (site, r)
    }

    fn put(&mut self, step: &Value) {
        let label = step["label"].as_str().expect("label");
        mock("DELETE", "/__mock/log", None);
        let (site, r) = self.save(step);
        assert!(r.status == 202 || r.status == 200, "{label}: {} {:.600}", r.status, r.body);
        let item = r.json();
        std::thread::sleep(SETTLE);
        let limits = json!({
            "queryLimit": field(&item, "baseSettings.queryLimit"),
            "grabLimit": field(&item, "baseSettings.grabLimit"),
            "limitsUnit": field(&item, "baseSettings.limitsUnit"),
        });
        self.indexers.get_mut(&site).expect("indexer").item = item;
        println!("--- {label}: {limits}");
        let up = self.upstream(&site);
        self.push(json!({"step": label, "limits": limits, "upstream": up}));
    }

    fn refused(&mut self, step: &Value) {
        let label = step["label"].as_str().expect("label");
        let (_, r) = self.save(step);
        assert_eq!(r.status, 400, "{label}: {} {:.600}", r.status, r.body);
        let errors: Vec<Value> = r
            .json()
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]}))
            .collect();
        println!("--- {label}: {errors:?}");
        self.push(json!({"step": label, "status": r.status, "errors": errors}));
    }

    fn health(&mut self, label: &str) {
        api(&self.key, "POST", "/api/v1/command", Some(&json!({"name": "CheckHealth"}).to_string()));
        std::thread::sleep(SETTLE);
        let list = |path: &str, pick: &dyn Fn(&Value) -> Value| -> Vec<Value> {
            api(&self.key, "GET", path, None).json().as_array().into_iter().flatten().map(pick).collect()
        };
        let health =
            list("/api/v1/health", &|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]}));
        let status = list(
            "/api/v1/indexerstatus",
            &|s| json!({"indexerId": s["indexerId"], "disabledTill": s["disabledTill"].is_string()}),
        );
        println!("--- {label}: health {health:?}; status {status:?}");
        self.push(json!({"step": label, "health": health, "indexer_status": status}));
    }

    /// Prowlarr's history, oldest first: event, success, Prowlarr's clock (`at`), and the query
    /// or grab's own data where it tells which request it was.
    fn history(&mut self, label: &str) {
        let r = api(&self.key, "GET", "/api/v1/history?page=1&pageSize=200&sortKey=date&sortDirection=ascending", None);
        assert_eq!(r.status, 200, "history: {}", r.body);
        let bases: Vec<String> = self.indexers.values().map(|ix| ix.base.clone()).collect();
        let events: Vec<Value> = r.json()["records"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let at = h["date"].as_str().and_then(crate::compare_limits::unix_of).map(|t| t - self.t0);
                let data = &h["data"];
                let url = data["url"].as_str().map(|u| bases.iter().fold(u.to_string(), |u, b| u.replace(b, "{SITE}/")));
                json!({
                    "event": h["eventType"], "successful": h["successful"], "at": at,
                    "query": data["query"], "queryType": data["queryType"], "source": data["source"],
                    "url": url,
                    "grabTitle": data["grabTitle"], "elapsedTime": data["elapsedTime"].is_string() || data["elapsedTime"].is_number(),
                })
            })
            .collect();
        println!("--- {label}: {} events", events.len());
        self.push(json!({"step": label, "history": events}));
    }

    /// Indexers stepping through their own lists at once, each list's next step run when due,
    /// the one due first first (on the stepped clock the lanes share one clock, so none may
    /// jump past another's due step). Each lane is `{"site", "steps"}`; a step is
    /// `{"until": <s>}` (due `s` seconds after `t0`), or `{"label", "config", "test"}`: the site
    /// given `config`, then a search (due once the indexer's back-off has run out, 3 s more for
    /// Prowlarr's clock reading) or with `test` Prowlarr's test of the indexer (due at once).
    /// Each lane's records go to the golden's `<site>`, with the indexer's id.
    fn lanes(&mut self, lanes: &'a [Value]) {
        let mut lanes: Vec<Lane> = lanes
            .iter()
            .map(|l| Lane {
                site: l["site"].as_str().expect("lane site").to_string(),
                steps: l["steps"].as_array().expect("lane steps"),
                next: 0,
                since: 0,
                out: Vec::new(),
            })
            .collect();
        while let Some((i, due)) = lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.next < l.steps.len())
            .map(|(i, l)| (i, self.due(l)))
            .min_by_key(|&(_, due)| due)
        {
            let lane = &mut lanes[i];
            let wait = due - self.now();
            if wait > 0 {
                println!("[{:>6} s] {}: {wait} s more, until {} s after t0", self.at(), lane.site, due - self.t0);
                self.wait_until(due);
            }
            let (steps, n) = (lane.steps, lane.next);
            lane.next += 1;
            if steps[n].get("until").is_none() {
                self.lane_step(lane, n, &steps[n]);
            }
        }
        for lane in lanes {
            let id = self.indexer(&lane.site).id;
            self.doc.insert(lane.site, json!({"id": id, "steps": lane.out}));
        }
    }

    /// When the lane's next step is due, in Prowlarr's unix seconds.
    fn due(&self, lane: &Lane) -> i64 {
        let now = self.now();
        let step = &lane.steps[lane.next];
        if let Some(at) = step["until"].as_i64() {
            return self.t0 + at;
        }
        if step["test"] == true {
            return now;
        }
        let status = status_of(&self.key, self.indexer(&lane.site).id);
        status["disabledTill"].as_str().and_then(unix).map_or(now, |till| (till + 3).max(now))
    }

    /// One lane step, now: the answer, the indexer's status after it and its back-off (Prowlarr's
    /// `disabledTill` less its `mostRecentFailure`), the site's requests before and during it.
    fn lane_step(&self, lane: &mut Lane, n: usize, step: &Value) {
        let site = lane.site.as_str();
        let id = self.indexer(site).id;
        let (next, between) = upstream_since(site, lane.since);
        lane.since = next;
        put_site(self.scenario, site, step["config"].as_str().expect("config"));
        let test = step["test"] == true;
        let sent = self.now();
        let r = if test {
            let item = api(&self.key, "GET", &format!("/api/v1/indexer/{id}"), None).body;
            api(&self.key, "POST", "/api/v1/indexer/test", Some(&item))
        } else {
            let q = format!("{site} {n}");
            self.get(&format!("/{id}/api?{}", encode(&[("t", "search"), ("q", &q)])))
        };
        std::thread::sleep(SETTLE);
        let status = status_of(&self.key, id);
        let (next, up) = upstream_since(site, lane.since);
        lane.since = next;
        let backoff =
            match (status["disabledTill"].as_str().and_then(unix), status["mostRecentFailure"].as_str().and_then(unix))
            {
                (Some(till), Some(last)) if till > sent - 1 => json!(till - last),
                _ => Value::Null,
            };
        let label = step["label"].as_str().expect("label");
        println!("[{:>6} s] {site}: {label} -> {} ; back-off {backoff}", self.at(), r.status);
        lane.out.push(json!({
            "step": label,
            "secs_since_prowlarr_start": self.at(),
            "sent_secs": sent - self.t0,
            "answer_status": r.status,
            "answer_body": if test { json!(r.body.chars().take(600).collect::<String>()) } else { Value::Null },
            "upstream_between": between,
            "upstream": up,
            "status": status,
            "backoff_s": backoff,
        }));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_next_local_time_is_at_least_20_minutes_ahead() {
        let now = 1_800_000_000;
        let t = super::next_local(now, 12, 30);
        let local = t + crate::compare::local_offset(t);
        assert_eq!(local.rem_euclid(86_400), 12 * 3600 + 1800);
        assert!(t >= now + 20 * 60 && t < now + 20 * 60 + 86_400, "{t} from {now}");
    }
}
