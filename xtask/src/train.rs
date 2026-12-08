//! The training load of the profile-guided build, run inside the rig by
//! `cargo xtask pgo train <set>` against the build `rig::dredgr_bin` names.
//!
//! Two sets: `bench`, the bench's own searches and bursts (`baseline::train`; with its Generic
//! Torznab and PassThePopcorn searches), and `shapes`, which
//! never touches the bench pages: the UNIT3D-style HTML list and API pages of `dredgr-mock`
//! (`style: unit3d`) read by the training definitions `rig/defs/dredgrtrain{html,json}.yml`
//! (written in the patterns the corpus uses most), at several row counts and settings, plus the
//! probe and feed definitions of `cargo xtask compare` on their pages, under the query matrix's
//! kinds of search, with downloads. `all` runs both. Training `shapes` alone and benching the
//! result shows how much of the gain is specific to the bench pages.
//!
//! A third set, `corpus`, runs every corpus definition with an L3 page through the server; it is
//! not in `all`. Neither are `avistaz` and `torrentday`, the bench's native AvistaZ and
//! TorrentDay searches (rows B7 and B8): [`ALL`] says why. Sets combine with `+`
//! (`shapes+bench+corpus`).
//!
//! Failure paths are left out on purpose: what training never runs is laid out as cold code.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{encode, mock};
use crate::http;
use crate::rig;

const HOST_SPACING: Duration = Duration::from_millis(2100);
const ROUNDS: usize = 30;

/// One training indexer: its definition, mock site and settings, and how many items a full
/// search returns (`None`: not checked, only that the search answered).
struct Site {
    def: &'static str,
    name: String,
    site: Value,
    settings: Vec<(&'static str, String)>,
    items: Option<usize>,
    /// Its downloads are served (the mock's generated torrents).
    downloads: bool,
}

/// The kinds of search an app sends, as in `compare`'s matrix (a subset).
const QUERIES: &[&[(&str, &str)]] = &[
    &[("t", "search")],
    &[("t", "search"), ("q", "mock show")],
    &[
        ("t", "tvsearch"),
        ("q", "The Show"),
        ("season", "1"),
        ("ep", "2"),
        ("imdbid", "tt0944947"),
        ("tvdbid", "121361"),
    ],
    &[("t", "tvsearch"), ("q", "The Show"), ("season", "3")],
    &[("t", "search"), ("q", "Amélie 2001")],
    &[("t", "movie"), ("imdbid", "0133093"), ("tmdbid", "603"), ("year", "1999")],
    &[("t", "movie"), ("q", "The Matrix")],
    &[("t", "search"), ("q", "x"), ("cat", "5000")],
    &[("t", "tvsearch")],
    &[("t", "search"), ("q", "x"), ("cat", "2000,100001")],
    &[("t", "music"), ("q", "x"), ("artist", "An Artist"), ("album", "An Album")],
    &[("t", "book"), ("q", "x")],
    &[("t", "search"), ("q", "Tom & Jerry's"), ("limit", "50"), ("offset", "0")],
];

fn sites() -> Vec<Site> {
    let mut out = Vec::new();
    // The training definitions at the row counts apps meet (most searches fill a 100-row page),
    // with their settings varied.
    for (def, kind) in [("dredgrtrainhtml", "html"), ("dredgrtrainjson", "json")] {
        for (k, total) in [100, 100, 100, 100, 100, 50, 20, 3].into_iter().enumerate() {
            let mut settings = vec![
                ("sort", ["created_at", "seeders", "size"][k % 3].to_string()),
                ("type", ["desc", "asc"][k % 2].to_string()),
            ];
            if k == 2 {
                settings.push(("freeleech", "true".into()));
            }
            if def == "dredgrtrainjson" && k == 3 {
                settings.push(("single_file_release_use_filename", "false".into()));
            }
            out.push(Site {
                def,
                name: format!("train{kind}{k}"),
                site: json!({"kind": kind, "style": "unit3d", "total": total}),
                settings,
                items: Some(total),
                downloads: true,
            });
        }
    }
    out.push(Site {
        def: "dredgrprobejson",
        name: "trainprobejson".into(),
        site: json!({"kind": "json", "total": 12}),
        settings: vec![("mode", "main".into())],
        items: None,
        downloads: false,
    });
    for def in ["dredgrfeedfull", "dredgrfeedmagnet", "dredgrfeedbare"] {
        out.push(Site {
            def,
            name: format!("train{}", def.trim_start_matches("dredgr")),
            site: json!({"kind": "json", "total": 12}),
            settings: Vec::new(),
            items: None,
            downloads: false,
        });
    }
    for (def, mode) in [
        ("dredgrprobehtml", "main"),
        ("dredgrprobeafter", "even"),
        ("dredgrprobedh", "plain"),
        ("dredgrprobedh", "both"),
    ] {
        let short = def.trim_start_matches("dredgr");
        let page =
            std::fs::read_to_string(rig::root().join(format!("rig/pages/{short}-{mode}.html"))).expect("probe page");
        out.push(Site {
            def,
            name: format!("train{short}{mode}"),
            site: json!({"kind": "html", "total": 0, "routes": [{"path": format!("probe/{mode}.php"), "body": page}]}),
            settings: vec![("mode", mode.into())],
            items: None,
            downloads: false,
        });
    }
    out
}

/// The `shapes` set: every site searched once per round, all at once as an app's fan-out does,
/// a round every host spacing; every fourth round fetches a download from each site that has
/// them instead.
pub fn shapes() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let sites = sites();
    let dir = rig::run_dir().join("train-shapes");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("training dir");
    let indexers: Vec<Value> = sites
        .iter()
        .enumerate()
        .map(|(n, s)| {
            let r = mock("PUT", &format!("/__mock/sites/{}", s.name), Some(&s.site.to_string()));
            assert_eq!(r.status, 200, "mock rejected site {}: {}", s.name, r.body);
            json!({
                "id": n + 1,
                "name": s.name,
                "definition": rig::root().join(format!("rig/defs/{}.yml", s.def)),
                "base_url": format!("http://127.0.6.{}:{}/site/{}/", n + 1, rig::MOCK_PORT, s.name),
                "settings": s.settings,
            })
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "trainkey0123456789abcdef",
        "data_dir": dir.join("data"),
        // No download of the upstream definitions in the rig.
        "definitions_url": "",
        "indexers": indexers,
    });
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write config");
    let sut = rig::start_dredgr_at(&rig::dredgr_bin(), &path, "train-shapes.log");
    let feed = |n: usize, params: &str| format!("{}/{}/api?{params}&apikey={}", sut.base, n + 1, sut.key);

    for (n, site) in sites.iter().enumerate() {
        let r = http::get(&feed(n, "t=caps"), 10).expect("caps");
        assert_eq!(r.status, 200, "caps of {}", site.name);
    }
    let start = Instant::now();
    let mut links: Vec<Option<String>> = vec![None; sites.len()];
    let (mut searches, mut downloads) = (0, 0);
    for round in 0..ROUNDS {
        let at = start + HOST_SPACING * round as u32;
        if let Some(wait) = at.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let query = QUERIES[round % QUERIES.len()];
        let fetch_round = round % 4 == 3;
        let results: Vec<(usize, Option<String>)> = std::thread::scope(|s| {
            let handles: Vec<_> = sites
                .iter()
                .enumerate()
                .map(|(n, site)| {
                    let link = links[n].clone();
                    let url = feed(n, &encode(query));
                    s.spawn(move || {
                        if fetch_round && site.downloads {
                            let link = link.expect("a link from an earlier round");
                            let (status, len) =
                                http::get_len(&link, 30).unwrap_or_else(|e| panic!("download from {}: {e}", site.name));
                            assert!(
                                status == 200 && len > 100,
                                "download from {}: status {status}, {len} bytes",
                                site.name
                            );
                            return (1, None);
                        }
                        let r = http::get(&url, 30).unwrap_or_else(|e| panic!("search on {}: {e}", site.name));
                        assert_eq!(r.status, 200, "search on {}: {:.300}", site.name, r.body);
                        let items = r.body.matches("<item>").count();
                        // Every training query reaches these sites, except kinds a definition
                        // does not take (answered empty without a request); asked for
                        // categories, the rows of other categories are dropped. A `limit` below
                        // the rows keeps every row, as Prowlarr does (`compare`'s `limit-below`).
                        if let Some(want) = site.items
                            && items != 0
                            && !query.iter().any(|(k, _)| *k == "cat")
                        {
                            assert_eq!(items, want, "items from {} for {query:?}", site.name);
                        }
                        let link = r
                            .body
                            .split("<link>")
                            .nth(1)
                            .and_then(|l| l.split("</link>").next())
                            .map(|l| l.replace("&amp;", "&"));
                        (0, link)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("training thread")).collect()
        });
        for (n, (fetched, link)) in results.into_iter().enumerate() {
            if fetched == 1 {
                downloads += 1;
            } else {
                searches += 1;
            }
            if link.is_some() {
                links[n] = link;
            }
        }
    }
    eprintln!(
        "training shapes: {searches} searches and {downloads} downloads on {} indexers in {:.0} s",
        sites.len(),
        start.elapsed().as_secs_f64()
    );
    // Dropping `sut` stops dredgr with SIGTERM; it exits through `exit`, which writes the profile.
}

/// One definition of the corpus with its L3 page, as its golden document records it.
pub(crate) struct CorpusPage {
    pub id: String,
    pub golden: Value,
    /// The L3 case (`l3-rss`): its params, page and Prowlarr's item count.
    pub case: Value,
}

/// The corpus definitions that have an L3 page, in the order of their golden directories; with
/// `part` `even` or `odd` every other one (by that order), so a build can be trained on one half
/// and measured on the other (`floor`'s `FLOOR_CORPUS`, the same rule).
pub(crate) fn corpus_pages(part: &str) -> Vec<CorpusPage> {
    let dir = crate::corpus::golden_dir();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|id| {
            let text = std::fs::read_to_string(dir.join(&id).join("search.json")).ok()?;
            let golden: Value = serde_json::from_str(&text).expect("golden json");
            let case = golden["cases"].as_array()?.iter().find(|c| c["case"] == "l3-rss")?.clone();
            Some(CorpusPage { id, golden, case })
        })
        .enumerate()
        .filter(|(i, _)| match part {
            "even" => i.is_multiple_of(2),
            "odd" => !i.is_multiple_of(2),
            _ => true,
        })
        .map(|(_, p)| p)
        .collect()
}

/// The `corpus` set: every upstream definition that reached L3 (`cargo xtask corpus`), each on
/// its generated page and behind its generated login, as the server meets them: the definition
/// as the corpus run loads it (links on its own mock host), the golden's settings. All indexers
/// at once, as an app's fan-out, each through the kinds of search of the query matrix in turn
/// for 30 s; the first search is the L3 case itself and must give Prowlarr's item count. A
/// definition whose selectors read the query (nipponsei's columns move when there are keywords)
/// gets the L3 case's query every round: its page was generated for that query alone.
/// `TRAIN_CORPUS=even|odd`: every other definition only (a hold-out for `floor`'s
/// `FLOOR_CORPUS`).
pub fn corpus() -> bool {
    use dredgr_engine::definition::load;
    use dredgr_engine::search::CompiledDefinition;

    rig::ensure_contained();
    let part = std::env::var("TRAIN_CORPUS").unwrap_or_else(|_| "all".into());
    let pages = corpus_pages(&part);
    let sources: std::collections::HashMap<String, crate::corpus::Source> =
        crate::corpus::sources().into_iter().map(|s| (s.id.clone(), s)).collect();
    let _mock = rig::start_mock();
    let dir = rig::run_dir().join("train-corpus");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("defs")).expect("training dir");
    let zone = crate::compare::SystemZone::new();
    let now = http::now_us() as i64 / 1_000_000;
    let mut query_shaped = vec![false; pages.len()];
    let indexers: Vec<Value> = pages
        .iter()
        .enumerate()
        .map(|(n, p)| {
            let g = &p.golden;
            let url = g["url"].as_str().expect("url");
            let host = url.trim_start_matches("http://").split(':').next().expect("host");
            let src = sources.get(&p.id).unwrap_or_else(|| panic!("{}: no upstream definition (rig/fetch.sh definitions)", p.id));
            assert_eq!(src.sha1, g["sha1"].as_str().unwrap_or(""), "{}: the upstream definition changed since the corpus run", p.id);
            query_shaped[n] = src.text.lines().any(|l| l.trim_start().trim_start_matches("- ").starts_with("selector:") && (l.contains(".Keywords") || l.contains(".Query.")));
            let text = crate::corpus::rewrite_links(&crate::corpus::rewrite_hosts(&src.text, url), url).expect("links");
            let loaded = load(&text);
            let compiled = CompiledDefinition::new(loaded.definition.expect("the corpus copy loads"), loaded.diagnostics);
            let settings = crate::corpus_search::pairs(&g["settings"]);
            let kind = if crate::corpus::kind_of(&compiled.definition) == "json" { "json" } else { "html" };
            let page = crate::corpus_search::Page::from_json(&p.case["page"]);
            let mut site = json!({"kind": kind, "total": 0, "host": host, "fallback": page.to_mock()});
            if matches!(crate::corpus::login_of(&compiled.definition).as_str(), "get" | "post" | "form") {
                let empty = crate::corpus_search::empty_page(&compiled.definition);
                let login = crate::corpus_login::site(&compiled, url, &settings, &empty, now, &zone).unwrap_or_else(|e| panic!("{}: login site: {e}", p.id));
                site["session"] = login["session"].clone();
                site["routes"] = login["routes"].clone();
            }
            let r = mock("PUT", &format!("/__mock/sites/corpus-{}", p.id), Some(&site.to_string()));
            assert_eq!(r.status, 200, "mock rejected the site of {}: {}", p.id, r.body);
            let path = dir.join("defs").join(format!("{}.yml", p.id));
            std::fs::write(&path, &text).expect("write definition");
            json!({"id": n + 1, "name": format!("corpus {}", p.id), "definition": path, "base_url": url, "settings": g["settings"]})
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "trainkey0123456789abcdef",
        "data_dir": dir.join("data"),
        // No download of the upstream definitions in the rig.
        "definitions_url": "",
        "indexers": indexers,
    });
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write config");
    let sut = rig::start_dredgr_at(&rig::dredgr_bin(), &path, "train-corpus.log");

    let start = Instant::now();
    let cpu_before = rig::cpu_us(sut.proc.pid());
    let failures = std::sync::Mutex::new(Vec::new());
    let searches = std::sync::atomic::AtomicUsize::new(0);
    // Each indexer on its own thread, its searches one after another (the server spaces them on
    // the site); no new search after this long, so the few definitions whose searches fetch a
    // page per row (1337x: 12 s each, 2 s apart) do fewer instead of holding up the rest.
    let budget = Duration::from_secs(30);
    std::thread::scope(|scope| {
        for (n, p) in pages.iter().enumerate() {
            let (failures, searches, sut, query_shaped) = (&failures, &searches, &sut, &query_shaped);
            scope.spawn(move || {
                for round in 0..=QUERIES.len() {
                    if round > 0 && start.elapsed() > budget {
                        break;
                    }
                    let own = round == 0 || query_shaped[n];
                    let params = if own {
                        crate::corpus_search::pairs(&p.case["params"])
                    } else {
                        QUERIES[round - 1].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
                    };
                    let pairs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                    let url = format!("{}/{}/api?{}&apikey={}", sut.base, n + 1, encode(&pairs), sut.key);
                    let failed = match http::get(&url, 60) {
                        Err(e) => Some(e.to_string()),
                        Ok(r) if r.status != 200 => Some(format!("status {}: {:.200}", r.status, r.body)),
                        Ok(r) => {
                            let items = r.body.matches("<item>").count() as u64;
                            let want = p.case["items"].as_u64().unwrap_or(0);
                            (own && items != want).then(|| format!("{items} items, Prowlarr {want}"))
                        }
                    };
                    searches.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(why) = failed {
                        failures.lock().unwrap().push(format!("{} ({:?}): {why}", p.id, pairs));
                    }
                }
            });
        }
    });
    let cpu = rig::cpu_us(sut.proc.pid()) - cpu_before;
    let searches = searches.into_inner();
    let failures = failures.into_inner().unwrap();
    eprintln!(
        "training corpus ({part}): {searches} searches on {} indexers in {:.0} s, {} failed",
        pages.len(),
        start.elapsed().as_secs_f64(),
        failures.len()
    );
    eprintln!(
        "training corpus ({part}): server CPU {:.0} ms over the searches, {:.1} us a search",
        cpu as f64 / 1e3,
        cpu as f64 / searches.max(1) as f64
    );
    for f in &failures {
        eprintln!("  {f}");
    }
    // Dropping `sut` stops dredgr with SIGTERM; it exits through `exit`, which writes the profile.
    failures.is_empty()
}

/// The parts of the default training set, `all`. The bench's AvistaZ and TorrentDay searches
/// (parts `avistaz` and `torrentday`) are left out: added to it, each made its own search faster
/// but the idle server bigger, measured on 2026-12-07 on an 8-core x86_64 VM (Ryzen 9 9955HX),
/// one commit built twice (`cargo xtask bench --ab --pgo --train-b all+<part> HEAD HEAD`, rows
/// `b` 5 rounds, rows `b7`/`b8` 3 rounds, medians):
///
/// - `avistaz`: B7 0.37 to 0.34 ms (-6%); G1 10.1 to 10.6 MB (+0.5 MB, every round higher).
/// - `torrentday`: B8 0.45 to 0.42 ms (-7%); G1 10.2 to 10.6 MB (+0.4 MB, every round higher).
///
/// B1 and B2 showed no measurable difference with either. 0.03 ms is lost next to a tracker's
/// round trip; half a megabyte of resident code is paid by every server all the time.
pub const ALL: &[&str] = &["shapes", "bench"];

/// The training sets a set name stands for: sets joined by `+` (`shapes+bench+corpus`), `all`
/// (the default) standing for [`ALL`]'s (`all+avistaz`); `None` for an unknown name.
pub fn parts(set: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = set.split('+').flat_map(|p| if p == "all" { ALL.to_vec() } else { vec![p] }).collect();
    parts.iter().all(|p| matches!(*p, "bench" | "shapes" | "corpus" | "avistaz" | "torrentday")).then_some(parts)
}

/// `cargo xtask pgo train <set>`, each part in turn (each with its own server process, whose
/// counts are merged); or `startup`, the start-up trace (`pgo.rs`), in its own profile.
pub fn run(set: &str) -> bool {
    if set == "startup" {
        crate::baseline::train_startup();
        return true;
    }
    let Some(parts) = parts(set) else {
        eprintln!("unknown training set {set:?}: all, or bench, shapes, corpus, avistaz and torrentday joined by +");
        return false;
    };
    for part in parts {
        let ok = match part {
            "bench" => {
                crate::baseline::train();
                true
            }
            "shapes" => {
                shapes();
                true
            }
            "corpus" => corpus(),
            native => {
                crate::baseline::train_native(native);
                true
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_leaves_out_the_native_trackers_searches() {
        assert_eq!(parts("all"), Some(vec!["shapes", "bench"]));
        assert!(!ALL.contains(&"avistaz") && !ALL.contains(&"torrentday"), "see ALL for the measurement");
    }

    #[test]
    fn all_expands_within_a_joined_set() {
        assert_eq!(parts("all+avistaz"), Some(vec!["shapes", "bench", "avistaz"]));
        assert_eq!(parts("bench+torrentday"), Some(vec!["bench", "torrentday"]));
        assert_eq!(parts("all+nothing"), None);
    }
}
