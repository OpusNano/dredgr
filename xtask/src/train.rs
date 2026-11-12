//! The training load of the profile-guided build (D-075, D-088), run inside the rig by
//! `cargo xtask pgo train <set>` against the build `rig::dredgr_bin` names.
//!
//! Two sets: `bench`, the bench's own searches and bursts (`baseline::train`), and `shapes`, which
//! never touches the bench pages: the UNIT3D-style HTML list and API pages of `dredgr-mock`
//! (`style: unit3d`) read by the training definitions `rig/defs/dredgrtrain{html,json}.yml`
//! (written in the patterns the corpus uses most), at several row counts and settings, plus the
//! probe and feed definitions of `cargo xtask compare` on their pages, under the query matrix's
//! kinds of search, with downloads. `all` runs both. Training `shapes` alone and benching the
//! result shows how much of the gain is specific to the bench pages.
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
    &[("t", "tvsearch"), ("q", "The Show"), ("season", "1"), ("ep", "2"), ("imdbid", "tt0944947"), ("tvdbid", "121361")],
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
            let mut settings = vec![("sort", ["created_at", "seeders", "size"][k % 3].to_string()), ("type", ["desc", "asc"][k % 2].to_string())];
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
    // `compare`'s probe and feed definitions on their pages (not `dredgrprobefwd`: it fails).
    out.push(Site { def: "dredgrprobejson", name: "trainprobejson".into(), site: json!({"kind": "json", "total": 12}), settings: vec![("mode", "main".into())], items: None, downloads: false });
    for def in ["dredgrfeedfull", "dredgrfeedmagnet", "dredgrfeedbare"] {
        out.push(Site { def, name: format!("train{}", def.trim_start_matches("dredgr")), site: json!({"kind": "json", "total": 12}), settings: Vec::new(), items: None, downloads: false });
    }
    for (def, mode) in [("dredgrprobehtml", "main"), ("dredgrprobeafter", "even"), ("dredgrprobedh", "plain"), ("dredgrprobedh", "both")] {
        let short = def.trim_start_matches("dredgr");
        let page = std::fs::read_to_string(rig::root().join(format!("rig/pages/{short}-{mode}.html"))).expect("probe page");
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
                // One loopback address per site: requests to one host are spaced.
                "base_url": format!("http://127.0.6.{}:{}/site/{}/", n + 1, rig::MOCK_PORT, s.name),
                "settings": s.settings,
            })
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "trainkey0123456789abcdef",
        "data_dir": dir.join("data"),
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
                            let (status, len) = http::get_len(&link, 30).unwrap_or_else(|e| panic!("download from {}: {e}", site.name));
                            assert!(status == 200 && len > 100, "download from {}: status {status}, {len} bytes", site.name);
                            return (1, None);
                        }
                        let r = http::get(&url, 30).unwrap_or_else(|e| panic!("search on {}: {e}", site.name));
                        assert_eq!(r.status, 200, "search on {}: {:.300}", site.name, r.body);
                        let items = r.body.matches("<item>").count();
                        // Every training query reaches these sites, except kinds a definition
                        // does not take (answered empty without a request); asked for
                        // categories, the rows of other categories are dropped. What `limit`
                        // below the site's row count should give is not settled against Prowlarr
                        // yet (dredgr keeps every row), so it is not checked here.
                        if let Some(want) = site.items
                            && items != 0
                            && !query.iter().any(|(k, _)| *k == "cat" || *k == "limit")
                        {
                            assert_eq!(items, want, "items from {} for {query:?}", site.name);
                        }
                        let link = r.body.split("<link>").nth(1).and_then(|l| l.split("</link>").next()).map(|l| l.replace("&amp;", "&"));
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
    eprintln!("training shapes: {searches} searches and {downloads} downloads on {} indexers in {:.0} s", sites.len(), start.elapsed().as_secs_f64());
    // Dropping `sut` stops dredgr with SIGTERM; it exits through `exit`, which writes the profile.
}

/// `cargo xtask pgo train <set>`: `all` (the default), `bench` or `shapes`.
pub fn run(set: &str) -> bool {
    match set {
        "all" => {
            shapes();
            crate::baseline::train();
        }
        "bench" => crate::baseline::train(),
        "shapes" => shapes(),
        other => {
            eprintln!("unknown training set {other:?}: all, bench or shapes");
            return false;
        }
    }
    true
}
