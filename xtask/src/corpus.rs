//! `cargo xtask corpus`: the upstream definitions themselves, run through the pinned Prowlarr and
//! through dredgr, compared (the coverage ladder of `docs/VERIFICATION.md` 2.1, D-103).
//!
//! Every definition keeps its own text except `links`, which is rewritten to a mock site on its
//! own loopback address (`127.10.x.y`); the mock answers by host, so paths that start at the
//! site's root still reach it. Prowlarr loads the rewritten copies as custom definitions. The run
//! records, per definition, the level it reached and why it stopped there:
//!
//! - L0: dredgr's strict loader accepts it (and whether the search flow can run it);
//! - L1: Prowlarr's `t=caps` document equals dredgr's, character for character, apart from the
//!   server title.
//!
//! Outputs, all rewritten by every run and never edited by hand: Prowlarr's answers in
//! `verify/golden/prowlarr-<version>/corpus/<id>/` (which `cargo test` replays), the coverage
//! record `coverage/definitions.json` and its rendering `docs/COVERAGE.md`.
//! Nothing here leaves loopback; the run happens inside the rig namespace.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dredgr_engine::definition::{Definition, ResponseKind, Severity, load};
use dredgr_engine::search::CompiledDefinition;
use dredgr_server::torznab;
use serde_json::{Value, json};

use crate::compare::{api, mock};
use crate::http;
use crate::rig;

/// One upstream definition file.
pub(crate) struct Source {
    pub id: String,
    /// Path under `vendor/indexers/definitions/`, such as `v11/abtorrents.yml`.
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
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e} (run rig/fetch.sh definitions)", dir.display()));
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

fn hex(bytes: &[u8]) -> String {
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
        // The block lasts until the next line that starts a top-level key.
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

/// The mock host of the `i`-th definition.
fn host_of(i: usize) -> String {
    format!("127.10.{}.{}", i / 200, 1 + i % 200)
}

/// One definition's way through the run.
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
}

/// Fill Prowlarr's schema entry for a definition: the mock's URL, and every empty text setting
/// with a placeholder (cookies, user names, passwords, API keys).
fn indexer_item(schema: &Value, e: &Entry) -> Value {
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
        let empty = field["value"].is_null() || field["value"] == "";
        if empty && matches!(field["type"].as_str(), Some("textbox" | "password")) {
            field["value"] = json!(if field["name"] == "cookie" { "dredgr=placeholder" } else { "dredgr" });
        }
    }
    item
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
        let is_custom = |l: &str| l.strip_prefix("    <category id=\"").and_then(|r| r.split('"').next()).and_then(|id| id.parse::<u32>().ok()).is_some_and(|id| id >= 100_000);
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

fn kind_of(def: &Definition) -> &'static str {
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

fn login_of(def: &Definition) -> String {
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
    let only: Option<Vec<String>> = std::env::var("CORPUS_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
    let mut entries: Vec<Entry> = sources()
        .into_iter()
        .enumerate()
        .filter(|(_, s)| only.as_ref().is_none_or(|o| o.contains(&s.id)))
        .map(|(i, src)| {
            let host = host_of(i);
            let url = format!("http://{host}:{}/", rig::MOCK_PORT);
            Entry { src, host, url, load_error: None, compiled: None, rewritten: None, prowlarr_id: None, prowlarr_error: None, caps: None, l1: None }
        })
        .collect();

    // L0, and the copies Prowlarr loads.
    for e in &mut entries {
        let loaded = load(&e.src.text);
        if let Some(d) = loaded.diagnostics.iter().find(|d| d.severity == Severity::Error) {
            e.load_error = Some(format!("{} (line {}): {}", d.path, d.line, d.message));
            continue;
        }
        let def = loaded.definition.expect("a definition without errors");
        let Some(text) = rewrite_links(&e.src.text, &e.url) else {
            e.load_error = Some("no top-level `links` list to point at the mock".into());
            continue;
        };
        // The copy must differ from the original in its links only.
        let copy = load(&text).definition.expect("the rewritten copy loads");
        assert_eq!(copy.links, vec![e.url.clone()], "{}: links not rewritten", e.src.id);
        assert_eq!(Definition { links: def.links.clone(), ..copy }, def, "{}: the copy differs beyond its links", e.src.id);
        e.compiled = Some(CompiledDefinition::new(def, loaded.diagnostics));
        e.rewritten = Some(text);
    }
    eprintln!("corpus: {} definitions, {} load in dredgr", entries.len(), entries.iter().filter(|e| e.compiled.is_some()).count());

    let _mock = rig::start_mock();
    for e in entries.iter().filter(|e| e.compiled.is_some()) {
        let kind = if kind_of(&e.compiled.as_ref().unwrap().definition) == "json" { "json" } else { "html" };
        let cfg = json!({"kind": kind, "total": 0, "host": e.host});
        let r = mock("PUT", &format!("/__mock/sites/corpus-{}", e.src.id), Some(&cfg.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site of {}: {}", e.src.id, r.body);
    }

    let data = rig::run_dir().join("prowlarr-corpus");
    let _ = std::fs::remove_dir_all(&data);
    let custom = data.join("Definitions/Custom");
    std::fs::create_dir_all(&custom).expect("custom definitions dir");
    for e in entries.iter().filter(|e| e.rewritten.is_some()) {
        let name = Path::new(&e.src.file).file_name().expect("file name");
        std::fs::write(custom.join(name), e.rewritten.as_deref().unwrap()).expect("write definition");
    }
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up after {:.1} s", prowlarr.version, prowlarr.ready_after.as_secs_f64());
    let schema = api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let by_name: BTreeMap<&str, &Value> = schema.iter().filter_map(|s| Some((s["definitionName"].as_str()?, s))).collect();

    for e in entries.iter_mut().filter(|e| e.compiled.is_some()) {
        let Some(s) = by_name.get(e.src.id.as_str()) else {
            e.prowlarr_error = Some("Prowlarr did not load the definition".into());
            continue;
        };
        let item = indexer_item(s, e);
        let r = api(&prowlarr.key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        if r.status == 201 {
            e.prowlarr_id = r.json()["id"].as_u64();
        } else {
            let v = r.json();
            let message = v[0]["errorMessage"].as_str().map_or_else(|| format!("{} {:.300}", r.status, r.body), str::to_string);
            e.prowlarr_error = Some(format!("adding the indexer failed: {message}"));
        }
    }
    let ids: Vec<u64> = entries.iter().filter_map(|e| e.prowlarr_id).collect();
    let r = api(&prowlarr.key, "PUT", "/api/v1/indexer/bulk", Some(&json!({"ids": ids, "enable": true}).to_string()));
    assert!(r.status / 100 == 2, "enabling the indexers failed: {} {:.500}", r.status, r.body);
    eprintln!("corpus: {} indexers added to Prowlarr", ids.len());

    // L1: caps.
    for e in entries.iter_mut() {
        let Some(id) = e.prowlarr_id else { continue };
        let url = rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={}", prowlarr.key));
        let reply = http::get(&url, 60).unwrap_or_else(|err| panic!("caps of {}: {err}", e.src.id));
        let ours = dredgr_caps(e.compiled.as_ref().unwrap());
        if let Ok(dir) = std::env::var("CORPUS_DUMP")
            && reply.body != ours
        {
            std::fs::create_dir_all(&dir).expect("dump dir");
            std::fs::write(Path::new(&dir).join(format!("{}.prowlarr.xml", e.src.id)), &reply.body).expect("dump");
            std::fs::write(Path::new(&dir).join(format!("{}.dredgr.xml", e.src.id)), &ours).expect("dump");
        }
        e.l1 = Some(if reply.status != 200 {
            Err(format!("Prowlarr answered {}", reply.status))
        } else {
            caps_compare(&reply.body, &ours)
        });
        e.caps = Some((reply.status, reply.body.replace(&prowlarr.key, "{APIKEY}")));
    }

    let golden = golden_dir();
    if only.is_none() {
        write_outputs(&entries, &version, &golden);
    }

    let mut differences: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        if let Some(Err(why)) = &e.l1 {
            differences.entry(why.clone()).or_default().push(&e.src.id);
        }
    }
    println!("corpus: {} definitions against Prowlarr {version} in {:.0} s", entries.len(), started.elapsed().as_secs_f64());
    println!("  L0 (load): {}", entries.iter().filter(|e| e.compiled.is_some()).count());
    println!("  in Prowlarr: {}", entries.iter().filter(|e| e.prowlarr_id.is_some()).count());
    println!("  L1 (caps equal): {}", entries.iter().filter(|e| matches!(e.l1, Some(Ok(_)))).count());
    println!("    of them equal but for the order of custom categories (declared): {}", entries.iter().filter(|e| matches!(e.l1, Some(Ok(Some(_))))).count());
    for e in &entries {
        if let Some(why) = e.load_error.as_ref().or(e.prowlarr_error.as_ref()) {
            println!("  {}: {why}", e.src.id);
        }
    }
    println!("\ncaps differences: {}", differences.values().map(Vec::len).sum::<usize>());
    for (why, ids) in &differences {
        println!("  x{:<3} {why}\n        {}", ids.len(), ids.join(", "));
    }
    println!("\nwritten: {}, coverage/definitions.json, docs/COVERAGE.md", golden.display());
    differences.is_empty() && entries.iter().all(|e| e.load_error.is_some() || e.prowlarr_id.is_some())
}

/// Prowlarr's answers into `verify/golden/`, the coverage record and its rendering.
fn write_outputs(entries: &[Entry], version: &str, golden: &Path) {
    let _ = std::fs::remove_dir_all(golden);
    for e in entries {
        let Some((status, body)) = &e.caps else { continue };
        let dir = golden.join(&e.src.id);
        std::fs::create_dir_all(&dir).expect("golden dir");
        let doc = json!({"prowlarr": version, "definition": e.src.id, "file": e.src.file, "sha1": e.src.sha1, "status": status, "body": body});
        std::fs::write(dir.join("caps.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write caps");
    }

    let record = coverage(entries, version);
    let coverage_dir = rig::root().join("coverage");
    std::fs::create_dir_all(&coverage_dir).expect("coverage dir");
    std::fs::write(coverage_dir.join("definitions.json"), serde_json::to_string_pretty(&record).expect("json") + "\n").expect("write coverage");
    std::fs::write(rig::root().join("docs/COVERAGE.md"), render(&record)).expect("write COVERAGE.md");
}

/// The coverage record: one entry per definition, sorted by id.
fn coverage(entries: &[Entry], version: &str) -> Value {
    let defs: Vec<Value> = entries
        .iter()
        .map(|e| {
            let def = e.compiled.as_ref().map(|c| &c.definition);
            let level = match (&e.compiled, &e.l1) {
                (None, _) => "none",
                (Some(_), Some(Ok(_))) => "L1",
                (Some(_), _) => "L0",
            };
            let stopped = e.load_error.clone().or_else(|| e.prowlarr_error.clone()).or_else(|| match &e.l1 {
                Some(Err(why)) => Some(format!("caps differ: {why}")),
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
                "declared": match &e.l1 {
                    Some(Ok(Some(what))) => json!([what]),
                    _ => json!([]),
                },
            })
        })
        .collect();
    json!({"prowlarr": version, "levels": "L0 loads in dredgr; L1 caps equal Prowlarr's (docs/VERIFICATION.md 2.1)", "definitions": defs})
}

/// `docs/COVERAGE.md` from the coverage record.
fn render(record: &Value) -> String {
    let defs = record["definitions"].as_array().expect("definitions");
    let count = |f: &dyn Fn(&Value) -> bool| defs.iter().filter(|d| f(d)).count();
    let mut out = String::new();
    out.push_str("# Definition coverage\n\n");
    out.push_str(&format!(
        "Generated by `cargo xtask corpus` from `coverage/definitions.json`; do not edit. Levels as in\n\
         `docs/VERIFICATION.md` 2.1, measured against Prowlarr {} on the pinned definitions\n\
         (`rig/pins.env`). Each entry carries the SHA-1 of the definition file it was checked on.\n\n",
        record["prowlarr"].as_str().unwrap_or("?")
    ));
    out.push_str("| Level | Definitions |\n|---|---|\n");
    out.push_str(&format!("| all | {} |\n", defs.len()));
    out.push_str(&format!("| L0 loads in dredgr | {} |\n", count(&|d| d["level"] != "none")));
    out.push_str(&format!("| L0, search flow runs it | {} |\n", count(&|d| d["search_flow"] == true)));
    out.push_str(&format!("| L1 caps equal Prowlarr's | {} |\n\n", count(&|d| d["level"] == "L1")));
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

    /// Prowlarr's caps for every corpus definition (`cargo xtask corpus`) against dredgr's writer,
    /// on the definition file they were recorded with.
    #[test]
    fn corpus_caps_equal_prowlarrs() {
        let dir = golden_dir();
        let Ok(read) = std::fs::read_dir(&dir) else {
            panic!("{} is missing: run `cargo xtask corpus`", dir.display());
        };
        let sources: BTreeMap<String, Source> = sources().into_iter().map(|s| (s.id.clone(), s)).collect();
        let mut failures = Vec::new();
        let mut n = 0;
        for entry in read {
            let path = entry.expect("entry").path().join("caps.json");
            let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).expect("json");
            let id = g["definition"].as_str().expect("definition");
            let Some(src) = sources.get(id) else {
                failures.push(format!("{id}: no such definition in vendor/ (definitions pin changed? rerun `cargo xtask corpus`)"));
                continue;
            };
            if g["sha1"] != src.sha1.as_str() {
                failures.push(format!("{id}: the definition changed since it was recorded (rerun `cargo xtask corpus`)"));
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
        assert!(failures.is_empty(), "{} of {n} corpus caps documents differ:\n{}", failures.len(), failures.join("\n"));
    }
}
