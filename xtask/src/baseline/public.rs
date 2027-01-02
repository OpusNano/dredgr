//! `cargo xtask bench public`: what a user of public definitions waits for. Six pinned
//! definitions, each against the mock's stand-in for its site (`public.rs` of `dredgr-mock`) at an
//! address and a latency of its own, every search asking all six at once.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Build, System, aggregate_releases, api, log_mark, mock_log_since, set_site, sleep_until};
use crate::http;
use crate::rig::ResultCache;
use crate::rig::{self, Sut};
use crate::stats::{Run, percentile};

struct Site {
    /// The definition's id, also the mock site's name and the stand-in it asks for.
    id: &'static str,
    latency_ms: u64,
    /// Releases in each of its answers.
    releases: usize,
    /// The definition writes `https://` and a setting for the host, which is URL-encoded and so
    /// takes no port: in the copy every system gets, that address is the stand-in's.
    fixed_address: bool,
}

const SITES: [Site; 6] = [
    Site { id: "thepiratebay", latency_ms: 120, releases: 100, fixed_address: true },
    Site { id: "nyaasi", latency_ms: 60, releases: 75, fixed_address: false },
    Site { id: "yts", latency_ms: 200, releases: 20, fixed_address: true },
    Site { id: "limetorrents", latency_ms: 250, releases: 50, fixed_address: false },
    Site { id: "world-torrent", latency_ms: 200, releases: 20, fixed_address: false },
    Site { id: "internetarchive", latency_ms: 400, releases: 100, fixed_address: false },
];

const FIXED_ADDRESS: &str = "https://{{ .Config.apiurl }}/";

/// Longer than any request spacing of the six definitions, so that a search after it finds every
/// site free.
const REST: Duration = Duration::from_secs(5);
const REPEAT_PAUSE: Duration = Duration::from_millis(500);
const REPEATS: usize = 30;
const CLIENT_TIMEOUT_S: u64 = 120;
const JACKETT_PORT: u16 = 9117;

const WARM_UP: &str = "Silent Harbour";
const REPEATED: &str = "Winter Garden";
const FIRST_ASKED: [&str; 10] = [
    "Copper Lantern",
    "Distant Thunder",
    "Glass Mountain",
    "Hidden Orchard",
    "Iron Meadow",
    "Lonely Planet",
    "Midnight Ferry",
    "Northern Lights",
    "Paper Kingdom",
    "Quiet River",
];
const BACK_TO_BACK: [&str; 12] = [
    "Amber Coast",
    "Broken Compass",
    "Crimson Valley",
    "Desert Wind",
    "Electric Forest",
    "Frozen Lake",
    "Golden Harvest",
    "Hollow Moon",
    "Island Express",
    "Jade Temple",
    "Karmic Wheel",
    "Lost Highway",
];

fn host(n: usize) -> String {
    rig::Range::PublicBench.host(n + 1)
}

fn address(n: usize) -> String {
    format!("http://{}:{}/", host(n), rig::MOCK_PORT)
}

fn definition(n: usize, site: &Site, pinned: &str) -> String {
    let expected = usize::from(site.fixed_address);
    assert_eq!(pinned.matches(FIXED_ADDRESS).count(), expected, "{}: addresses made from `apiurl`", site.id);
    pinned.replace(FIXED_ADDRESS, &address(n))
}

/// The six definitions: the file name, `<id>.yml`, and the text of each.
fn definitions() -> Vec<(String, String)> {
    let pinned = crate::corpus::sources();
    let of = |(n, site): (usize, &Site)| {
        let source = pinned.iter().find(|s| s.id == site.id).unwrap_or_else(|| panic!("no definition {}", site.id));
        (format!("{}.yml", site.id), definition(n, site, &source.text))
    };
    SITES.iter().enumerate().map(of).collect()
}

fn write_definitions(dir: &Path) {
    std::fs::create_dir_all(dir).expect("definitions dir");
    for (name, text) in definitions() {
        std::fs::write(dir.join(name), text).expect("write definition");
    }
}

type Ids = BTreeMap<&'static str, u64>;

/// A system with the six indexers, and how it is asked for all of them at once.
struct Started {
    sut: Sut,
    /// The search's address up to its term.
    search: String,
    ids: Ids,
    /// Reads the releases out of an answer's body, in a shape [`fault_of`] takes.
    read: fn(&str, &Ids) -> Value,
}

fn read_json(body: &str, _: &Ids) -> Value {
    serde_json::from_str(body).unwrap_or_default()
}

fn start(system: System, build: Option<&Build>) -> Started {
    match system {
        System::Dredgr => start_dredgr(&build.expect("a dredgr build").bin),
        System::Prowlarr => start_prowlarr(),
        System::Jackett => start_jackett(system, ResultCache::Shipped),
        System::JackettCacheOff => start_jackett(system, ResultCache::Off),
    }
}

fn start_dredgr(bin: &Path) -> Started {
    let dir = rig::run_dir().join("dredgr-public");
    let _ = std::fs::remove_dir_all(&dir);
    let defs = dir.join("defs");
    write_definitions(&defs);
    let ids: Ids = SITES.iter().map(|s| s.id).zip(1..).collect();
    let indexers: Vec<Value> = SITES
        .iter()
        .enumerate()
        .map(|(n, s)| {
            let file = defs.join(format!("{}.yml", s.id));
            json!({"id": ids[s.id], "name": s.id, "definition": file, "base_url": address(n)})
        })
        .collect();
    let config = dir.join("dredgr.json");
    let text = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "benchkey0123456789abcdef",
        "data_dir": dir.join("data"),
        "definitions_url": "",
        "indexers": indexers,
    });
    std::fs::write(&config, text.to_string()).expect("write dredgr config");
    let sut = rig::start_dredgr_at(bin, &config, "dredgr-public.log");
    Started { search: search_address(&sut, "/dredgr/v1/search", &ids), sut, ids, read: read_json }
}

fn start_prowlarr() -> Started {
    let _ = std::fs::remove_dir_all(rig::prowlarr_data_dir());
    write_definitions(&rig::prowlarr_data_dir().join("Definitions/Custom"));
    let sut: Sut = rig::start_prowlarr().into();
    let schema = api(&sut, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut ids = Ids::new();
    for (n, site) in SITES.iter().enumerate() {
        let mut item = schema
            .iter()
            .find(|s| s["definitionName"] == site.id)
            .unwrap_or_else(|| panic!("{} not in Prowlarr's schema", site.id))
            .clone();
        item["enable"] = json!(true);
        item["appProfileId"] = json!(1);
        item["priority"] = json!(25);
        item["name"] = json!(site.id);
        for field in item["fields"].as_array_mut().expect("fields") {
            if field["name"] == "baseUrl" {
                field["value"] = json!(address(n));
            }
        }
        let r = api(&sut, "POST", "/api/v1/indexer", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {} failed: {} {:.400}", site.id, r.status, r.body);
        ids.insert(site.id, r.json()["id"].as_u64().expect("indexer id"));
    }
    Started { search: search_address(&sut, "/api/v1/search", &ids), sut, ids, read: read_json }
}

fn start_jackett(system: System, cache: ResultCache) -> Started {
    let data = rig::run_dir().join("jackett-public");
    let jackett = rig::start_jackett(&data, JACKETT_PORT, None, cache, &definitions());
    for (n, site) in SITES.iter().enumerate() {
        let path = format!("/api/v2.0/indexers/{}/config", site.id);
        let mut form = jackett.admin("GET", &path, None).json();
        let items = form.as_array_mut().unwrap_or_else(|| panic!("{}: no config form from Jackett", site.id));
        let address_item = items.iter_mut().find(|i| i["id"] == "sitelink").expect("Jackett's item for the address");
        address_item["value"] = json!(address(n));
        let r = jackett.admin("POST", &path, Some(&form.to_string()));
        assert!((200..300).contains(&r.status), "adding {} failed: {} {:.400}", site.id, r.status, r.body);
    }
    let sut = Sut {
        name: system.name(),
        version: rig::pin("JACKETT_VERSION"),
        base: jackett.url(""),
        proc: jackett.proc,
        key: jackett.key,
        ready_after: jackett.ready_after,
    };
    let search = format!("{}/api/v2.0/indexers/all/results/torznab/api?apikey={}&t=search&q=", sut.base, sut.key);
    Started { search, sut, ids: SITES.iter().map(|s| s.id).zip(1..).collect(), read: read_feed }
}

/// The releases of the Torznab feed of Jackett's `all` indexer, which names each one's own indexer
/// in a `jackettindexer` element.
fn read_feed(body: &str, ids: &Ids) -> Value {
    let between = |text: &str, from: &str, to: &str| -> Option<String> {
        text.split_once(from).and_then(|(_, rest)| rest.split_once(to)).map(|(inner, _)| inner.to_string())
    };
    if !body.contains("<channel>") {
        return Value::Null;
    }
    body.split("<item>")
        .skip(1)
        .map(|item| {
            let indexer = between(item, "<jackettindexer id=\"", "\"").unwrap_or_default();
            json!({
                "indexerId": ids.get(indexer.as_str()),
                "guid": between(item, "<guid>", "</guid>"),
                "title": between(item, "<title>", "</title>"),
            })
        })
        .collect()
}

fn search_address(sut: &Sut, path: &str, ids: &Ids) -> String {
    let ids: String = ids.values().map(|id| format!("&indexerIds={id}")).collect();
    format!("{}{path}?type=search{ids}&query=", sut.base)
}

/// What is wrong with the answer to `term`: every site's releases must be there, each once and
/// titled with the term's words, so that no time is short because something was left out.
fn fault_of(answer: &Value, ids: &Ids, term: &str) -> Option<String> {
    let (mut statuses, mut messages) = (BTreeMap::new(), BTreeSet::new());
    let Some(releases) = aggregate_releases(answer, &mut statuses, &mut messages) else {
        return Some("not a search's answer".into());
    };
    let words: Vec<String> = term.split(' ').map(str::to_lowercase).collect();
    for site in &SITES {
        let of_site: Vec<&Value> = releases.iter().filter(|r| r["indexerId"] == ids[site.id]).collect();
        let distinct: BTreeSet<&str> = of_site.iter().filter_map(|r| r["guid"].as_str()).collect();
        if (of_site.len(), distinct.len()) != (site.releases, site.releases) {
            return Some(format!(
                "{}: {} releases, {} different, of {}; statuses {statuses:?} {messages:?}",
                site.id,
                of_site.len(),
                distinct.len(),
                site.releases
            ));
        }
        let strange = of_site.iter().find(|r| {
            let title = r["title"].as_str().unwrap_or_default().to_lowercase();
            !words.iter().all(|w| title.contains(w.as_str()))
        });
        if let Some(r) = strange {
            return Some(format!("{}: {} answers {term:?}", site.id, r["title"]));
        }
    }
    None
}

/// Searches for `term` and returns the time until the whole answer was read, in ms.
fn search(s: &Started, term: &str) -> f64 {
    let url = format!("{}{}", s.search, term.replace(' ', "%20"));
    let r = http::request("GET", &url, &[("X-Api-Key", &s.sut.key)], None, CLIENT_TIMEOUT_S)
        .unwrap_or_else(|e| panic!("{term:?}: {e}"));
    assert_eq!(r.status, 200, "{term:?}: {:.400}", r.body);
    if let Some(fault) = fault_of(&(s.read)(&r.body, &s.ids), &s.ids, term) {
        panic!("{} answered {term:?} wrongly: {fault}", s.sut.name);
    }
    r.total_ms()
}

/// What is wrong with the sites' requests for a term asked `repeats` times more: with its cache on
/// Jackett sends none, with it off at least one to each site every time. Anything else means that
/// Jackett did not take the setting.
fn cache_fault(cache: ResultCache, log: &[Value], repeats: usize) -> Option<String> {
    SITES.iter().find_map(|s| {
        let n = log.iter().filter(|e| e["site"] == s.id).count();
        let as_set = match cache {
            ResultCache::Shipped => n == 0,
            ResultCache::Off => n >= repeats,
        };
        (!as_set).then(|| format!("{}: {n} requests for {repeats} repeated searches, its cache {cache:?}", s.id))
    })
}

fn requests_per_search(log: &[Value], searches: usize) -> BTreeMap<&'static str, f64> {
    SITES
        .iter()
        .map(|s| {
            let n = log.iter().filter(|e| e["site"] == s.id).count();
            (s.id, (n as f64 / searches as f64 * 100.0).round() / 100.0)
        })
        .collect()
}

/// Searches for `terms` in turn, each `pause` after the last answer, and records the row. Returns
/// the sites' requests after the first search.
fn row(run: &mut Run, s: &Started, id: &str, scenario: &str, terms: &[&str], pause: Duration) -> Vec<Value> {
    std::thread::sleep(REST);
    let mark = log_mark();
    let mut next = Instant::now();
    let mut ms = Vec::with_capacity(terms.len());
    let mut after_first = mark;
    for term in terms {
        sleep_until(next);
        ms.push(search(s, term));
        if ms.len() == 1 {
            after_first = log_mark();
        }
        next = Instant::now() + pause;
    }
    let requests = requests_per_search(&mock_log_since(mark), terms.len());
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let (mean, p95) = (r1(ms.iter().sum::<f64>() / ms.len() as f64), r1(percentile(&ms, 95.0)));
    let mut extra = json!({
        "mean": mean,
        "p95": p95,
        "requests_per_search": requests,
        "site_latency_ms": SITES.iter().map(|s| (s.id, s.latency_ms)).collect::<BTreeMap<_, _>>(),
        "each_ms": ms.iter().copied().map(r1).collect::<Vec<_>>(),
    });
    if id == "public-first" {
        extra["floor_ms"] = json!(SITES.iter().map(|s| s.latency_ms).max());
    }
    run.dist("public", id, scenario, "ms", &ms, extra);
    eprintln!("       {}: {id} mean {mean} ms, p95 {p95} ms; requests per search: {requests:?}", s.sut.name);
    mock_log_since(after_first)
}

pub(super) fn run(systems: &[(System, Option<&Build>)], date: &str) -> Vec<Run> {
    systems.iter().map(|&(system, build)| measure(system, build, date)).collect()
}

fn measure(system: System, build: Option<&Build>, date: &str) -> Run {
    for (n, site) in SITES.iter().enumerate() {
        set_site(site.id, json!({"public": site.id, "host": host(n), "latency_ms": site.latency_ms}));
    }
    let s = start(system, build);
    std::thread::sleep(REST);
    search(&s, WARM_UP);
    let client = s.sut.base.trim_start_matches("http://").to_string();
    let mut run = Run {
        date: date.to_string(),
        commit: rig::git_commit(),
        system: s.sut.name.to_string(),
        version: s.sut.version.clone(),
        rows: Vec::new(),
        load: Some(rig::Load::now()),
        last_others: (0, 0.0),
        tag: String::new(),
        last_work: http::work_of(&client),
        client: Some(client),
    };
    let pid = s.sut.proc.pid();
    rig::forget_peak_memory(pid);
    let (cpu, started) = (rig::cpu_us(pid), Instant::now());
    row(
        &mut run,
        &s,
        "public-first",
        "search of six public definitions, each term for the first time, 5 s apart",
        &FIRST_ASKED,
        REST,
    );
    let repeated = row(
        &mut run,
        &s,
        "public-repeat",
        "search of six public definitions, one term repeated, 0.5 s apart",
        &[REPEATED; REPEATS],
        REPEAT_PAUSE,
    );
    let cache = match system {
        System::Jackett => Some(ResultCache::Shipped),
        System::JackettCacheOff => Some(ResultCache::Off),
        System::Prowlarr | System::Dredgr => None,
    };
    if let Some(fault) = cache.and_then(|c| cache_fault(c, &repeated, REPEATS - 1)) {
        panic!("{}: {fault}", s.sut.name);
    }
    row(
        &mut run,
        &s,
        "public-nopause",
        "search of six public definitions, different terms back to back",
        &BACK_TO_BACK,
        Duration::ZERO,
    );
    let cpu_ms = (rig::cpu_us(pid) - cpu) as f64 / 1000.0;
    let peak_mb = rig::memory_kb(pid).1 as f64 / 1024.0;
    let searches = FIRST_ASKED.len() + REPEATS + BACK_TO_BACK.len();
    let over = json!({"searches": searches, "wall_s": started.elapsed().as_secs_f64().round()});
    run.value("public", "public-cpu", "CPU time over the three search rows", "ms", cpu_ms, over.clone());
    run.value("public", "public-mem", "peak resident memory over the three search rows", "MB", peak_mb, over);
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Ids {
        SITES.iter().map(|s| s.id).zip(1..).collect()
    }

    fn whole_answer(term: &str) -> Vec<Value> {
        let title = term.replace(' ', ".");
        let of = |s: &Site| -> Vec<Value> {
            let id = ids()[s.id];
            (0..s.releases)
                .map(|i| json!({"indexerId": id, "guid": format!("{id}/{i}"), "title": format!("{title}.{i}")}))
                .collect()
        };
        SITES.iter().flat_map(of).collect()
    }

    #[test]
    fn only_a_whole_answer_to_the_term_passes() {
        let whole = whole_answer("Glass Mountain");
        assert_eq!(fault_of(&json!(whole), &ids(), "Glass Mountain"), None);
        let fault = |answer: Value, term: &str| fault_of(&answer, &ids(), term).expect("a fault");
        assert!(fault(json!(whole), "Glass River").starts_with("thepiratebay: "), "another term's answer");
        assert!(fault(json!(whole[1..]), "Glass Mountain").starts_with("thepiratebay: 99 releases"));
        let mut twice = whole.clone();
        twice[1] = twice[0].clone();
        assert!(fault(json!(twice), "Glass Mountain").starts_with("thepiratebay: 100 releases, 99 different"));
        assert_eq!(fault(json!({"error": "no"}), "Glass Mountain"), "not a search's answer");
    }

    #[test]
    fn jacketts_feed_is_read_as_any_other_answer() {
        let feed = |rows: &[Value]| -> String {
            let ids = ids();
            let item = |r: &Value| {
                let site = ids.iter().find(|(_, id)| r["indexerId"] == **id).expect("a site").0;
                let text = |k: &str| r[k].as_str().expect("text").to_string();
                let (title, guid) = (text("title"), text("guid"));
                format!(
                    "<item><title>{title}</title><guid>{guid}</guid><jackettindexer id=\"{site}\">x</jackettindexer></item>"
                )
            };
            format!("<rss><channel><title>all</title>{}</channel></rss>", rows.iter().map(item).collect::<String>())
        };
        let whole = whole_answer("Glass Mountain");
        let fault = |body: &str| fault_of(&read_feed(body, &ids()), &ids(), "Glass Mountain");
        assert_eq!(fault(&feed(&whole)), None);
        assert!(fault(&feed(&whole[1..])).expect("a fault").starts_with("thepiratebay: 99 releases"));
        assert_eq!(fault("<error code=\"100\" />").as_deref(), Some("not a search's answer"));
    }

    #[test]
    fn a_cache_setting_not_taken_fails_the_run() {
        let log = |searches: usize| -> Vec<Value> {
            (0..searches).flat_map(|_| SITES.iter().map(|s| json!({"site": s.id}))).collect()
        };
        assert_eq!(cache_fault(ResultCache::Shipped, &log(0), 29), None);
        assert_eq!(cache_fault(ResultCache::Off, &log(29), 29), None);
        assert!(cache_fault(ResultCache::Shipped, &log(1), 29).is_some());
        assert!(cache_fault(ResultCache::Off, &log(28), 29).is_some());
        let one_site_silent: Vec<Value> = log(29).into_iter().filter(|e| e["site"] != "yts").collect();
        assert!(cache_fault(ResultCache::Off, &one_site_silent, 29).expect("a fault").starts_with("yts: 0 requests"));
    }

    #[test]
    fn requests_are_counted_for_each_site() {
        let log = [json!({"site": "nyaasi"}), json!({"site": "nyaasi"}), json!({"site": "yts"}), json!({"site": "x"})];
        let n = requests_per_search(&log, 2);
        assert_eq!((n["nyaasi"], n["yts"], n["limetorrents"], n.len()), (1.0, 0.5, 0.0, 6));
    }

    #[test]
    fn no_term_is_searched_twice_but_the_repeated_one() {
        let all: Vec<&str> = FIRST_ASKED.iter().chain(&BACK_TO_BACK).chain([&WARM_UP, &REPEATED]).copied().collect();
        assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
    }

    #[test]
    fn only_the_address_changes_in_a_definition() {
        let pinned = "a: 1\n- path: \"https://{{ .Config.apiurl }}/q.php?q={{ .Keywords }}\"\n";
        assert_eq!(
            definition(0, &SITES[0], pinned),
            "a: 1\n- path: \"http://127.0.27.1:18100/q.php?q={{ .Keywords }}\"\n"
        );
        assert_eq!(definition(1, &SITES[1], "a: 1\n"), "a: 1\n");
    }
}
