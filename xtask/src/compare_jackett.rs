//! `cargo xt compare jackett [<tracker>...]`: native trackers recorded against Jackett, the
//! reference for trackers Prowlarr lacks (`docs/research/jackett-only.md`).
//!
//! A tracker's model and case table are the ones `compare native` plays to Prowlarr
//! ([`compare_native::Tracker`], the cases phase only); [`REFERENCES`] adds what Jackett calls
//! the tracker and its settings. Jackett holds one indexer of each kind, so every group runs in
//! a Jackett of its own (started fresh, its result cache off), [`rig::record_threads`] of them
//! at once (at most [`LANES`]): the site as the mock plays it, the indexer configured as a user
//! configures it (Jackett tests it while saving), its Torznab feed's searches and caps, the
//! download links fetched through Jackett, its test action. Prowlarr's other steps have no
//! counterpart in Jackett and are kept as skipped: a forced save (Jackett saves only what
//! passes), what Prowlarr's database keeps, the stepped clock. A tracker whose API is at another
//! host ([`Tracker::api_host`]) is played at the names Prowlarr's recording uses, which its
//! Jackett reaches through the mock's proxy; at one fixed name (Knaben's) its groups run one
//! after another.
//!
//! Written per tracker to `verify/golden/jackett-<version>/native/<tracker>.json` (bodies and
//! site models in `native/<tracker>/`), with a digest of its model, table and Jackett's
//! settings; unchanged digests are not recorded again (`NATIVE_FRESH=1` records them anyway,
//! `--fill-cases` only writes the table and site models in, as `compare native`'s does). Jackett's address
//! in its links is written `{JACKETT}`, its key `{APIKEY}`. The replay is
//! `compare_jackett::replay`. Nothing leaves loopback; the run happens inside the rig namespace.

use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};

use crate::compare::{encode, feed_items, kept_headers, mock, mock_log, mock_seq, scrub_key};
use crate::compare_native::{self as native, Group, Phase, Step, Tracker};
use crate::corpus::hex;
use crate::http;
use crate::rig;

#[cfg(test)]
mod replay;

/// Bumped when what a step records or how a group runs changes: every tracker is recorded again.
const FORMAT: u32 = 1;

/// The most Jacketts at once.
const LANES: usize = 4;

/// A native tracker as Jackett has it.
pub struct Reference {
    /// The tracker's name in [`native::TRACKERS`] (one Prowlarr has too) or
    /// [`native::JACKETT_ONLY`].
    pub tracker: &'static str,
    /// Jackett's indexer id (`/api/v2.0/indexers/<id>/...`).
    pub id: &'static str,
    /// A group's settings (Prowlarr's names, as the case table writes them) under Jackett's
    /// config item ids; the site's address is always Jackett's `sitelink`.
    pub settings: &'static [(&'static str, &'static str)],
}

/// The trackers recorded against Jackett. TorrentsCSV is the check of the harness: Prowlarr has
/// it too, and its replay against Jackett's recording must agree with Prowlarr's.
pub const REFERENCES: &[Reference] = &[
    Reference { tracker: "torrentscsv", id: "torrentscsv", settings: &[] },
    Reference {
        tracker: "simurg",
        id: "simurg",
        settings: &[("apikey", "apikey"), ("useFreeleechToken", "usefreeleechtokenswhenavailable")],
    },
    Reference {
        tracker: "torrentnetwork",
        id: "torrentnetwork",
        settings: &[("username", "username"), ("password", "password"), ("freeleech", "filterfreeleechonly")],
    },
    Reference {
        tracker: "anilibria",
        id: "anilibria",
        // Jackett's ids are its labels lower-cased without spaces.
        settings: &[
            ("englishTitleOnly", "improvesonarrcompatibilitybyreturningtheenglishtitleinsteadoftherussiantitle."),
            ("addSeasonToTitle", "improvesonarrcompatibilitybytryingtobetterparseseasoninformationinreleasetitles."),
            (
                "addRussianToTitle",
                "addrustoendofalltitlestoimprovelanguagedetectionbysonarr.willcauseenglish-onlyresultstobemisidentified.",
            ),
        ],
    },
    Reference { tracker: "audiobookbay", id: "audiobookbay", settings: &[] },
    Reference { tracker: "mejortorrent", id: "mejortorrent", settings: &[("matchWords", "matchwordsintitle")] },
    Reference { tracker: "dontorrent", id: "dontorrent", settings: &[("matchWords", "matchwordsintitle")] },
    Reference {
        tracker: "lostfilm",
        id: "lostfilm",
        settings: &[
            ("username", "username"),
            ("password", "password"),
            ("captchaText", "captchatext"),
            ("captchaCookie", "captchacookie"),
        ],
    },
    Reference {
        tracker: "mteamtp",
        id: "mteamtp",
        settings: &[("apiKey", "apikey"), ("freeleechOnly", "searchfreeleechonly")],
    },
    Reference { tracker: "knaben", id: "knaben", settings: &[] },
    Reference {
        tracker: "tamilmv",
        id: "tamilmv",
        settings: &[
            ("stripPrefix", "stripwebsiteprefixfromtorrenttitles"),
            ("filterSamples", "filterouttrailers,samples,andpromoreleases"),
        ],
    },
];

pub fn tracker(r: &Reference) -> &'static Tracker {
    native::TRACKERS
        .iter()
        .chain(native::RECORDED_ONLY)
        .chain(native::JACKETT_ONLY)
        .find(|t| t.name == r.tracker)
        .unwrap_or_else(|| panic!("no native tracker {}", r.tracker))
}

pub fn golden_dir() -> std::path::PathBuf {
    rig::root().join(format!("verify/golden/jackett-{}/native", rig::pin("JACKETT_VERSION")))
}

/// The digest of what a tracker's recording sends to Jackett and the mock.
pub fn digest(r: &Reference) -> String {
    digest_of(r, &table(r))
}

/// The table recorded against Jackett: the one stored in the newest Jackett golden with the
/// tracker's own groups in it ([`native::with_own`]).
pub fn table(r: &Reference) -> Vec<Group> {
    native::with_own(
        native::stored_table(native::newest_golden("jackett", "native"), r.tracker),
        Phase::Cases.own(tracker(r)),
    )
}

/// [`digest`] of the table `groups` (a golden's stored one, [`native::stored_groups`]).
pub fn digest_of(r: &Reference, groups: &[Group]) -> String {
    let t = tracker(r);
    let doc = json!({"format": FORMAT, "jackett": rig::pin("JACKETT_VERSION"), "name": t.name, "id": r.id, "settings": r.settings, "groups": groups});
    hex(&dredgr_engine::sha1::sha1(doc.to_string().as_bytes()))
}

/// Config forms Jackett cannot build in the rig: its setup asks the site's default address
/// (LostFilm's for a captcha), which fails here. The form's item ids, sent with the group's
/// values instead (Jackett's ids are its items' names in lower case, without spaces).
const FORMS: &[(&str, &[&str])] =
    &[("lostfilm", &["sitelink", "username", "password", "captchaimage", "captchatext", "captchacookie"])];

/// Jackett's config of a group: its config items with the group's base URL as `sitelink` and
/// the group's settings under Jackett's ids. A setting Jackett has no item for fails the run.
fn config_for(form: &Value, r: &Reference, group: &Group, base: &str) -> Value {
    let mut items =
        form.as_array().cloned().unwrap_or_else(|| panic!("{}: Jackett's config form is not a list: {form}", r.id));
    for item in &mut items {
        if item["id"] == "sitelink" {
            item["value"] = json!(base);
        }
    }
    for (name, value) in &group.settings {
        if *name == "baseUrl" {
            continue;
        }
        let id = r
            .settings
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| *id)
            .unwrap_or_else(|| panic!("{}/{}: no Jackett item for the setting {name}", r.tracker, group.name));
        let ids: Vec<String> = items.iter().map(|i| i["id"].to_string()).collect();
        let item = items.iter_mut().find(|i| i["id"] == id).unwrap_or_else(|| {
            panic!("{}: no item {id} in Jackett's config form (its items: {})", r.id, ids.join(", "))
        });
        item["value"] = serde_json::from_str(&native::with_base(&value.to_string(), base)).expect("a setting's JSON");
    }
    json!(items)
}

/// Jackett's answer as the golden keeps it: its address and key named.
fn named(body: &str, j: &rig::Jackett) -> String {
    scrub_key(body, &j.key).replace(&j.url(""), "{JACKETT}")
}

/// A Torznab error of Jackett's as the golden keeps it: its code and the first line of its
/// description (the rest is Jackett's stack trace); any other answer as it is.
fn kept_error(body: &str) -> String {
    let Some((_, rest)) = body.split_once("<error ") else { return body.to_string() };
    let attr =
        |name: &str| rest.split_once(&format!("{name}=\"")).and_then(|(_, v)| v.split_once('"')).map_or("", |(v, _)| v);
    let first = attr("description").split("&#xA;").next().unwrap_or("");
    format!("<error code=\"{}\" description=\"{first}\" />", attr("code"))
}

/// One group's steps against a Jackett of its own, recorded.
fn record_group(j: &rig::Jackett, r: &Reference, t: &Tracker, group: &Group, host: &str, bodies: &Path) -> Value {
    let site = native::site_name(t.name, group.name);
    let base = native::site_at(t, host);
    let name = format!("{}-{}", t.name, group.name);
    let feed =
        |query: &str| j.url(&format!("/api/v2.0/indexers/{}/results/torznab/api?{query}&apikey={}", r.id, j.key));
    let mut form = j.admin("GET", &format!("/api/v2.0/indexers/{}/config", r.id), None).json();
    if let (false, Some((_, ids))) = (form.is_array(), FORMS.iter().find(|f| f.0 == r.tracker)) {
        form = json!(ids.iter().map(|id| json!({"id": id, "value": ""})).collect::<Vec<_>>());
    }
    let config = config_for(&form, r, group, &base).to_string();
    let mut saved = false;
    // A save was refused, and no try after it is to come: the steps that need the indexer are
    // kept as skipped (Jackett serves no feed of an indexer it did not save).
    let mut unsaved = false;
    let mut last_feed = String::new();
    let mut steps = Vec::new();
    for step in &group.steps {
        let seq = mock_seq();
        let started = Instant::now();
        let skipped = |kind: &str| json!({"step": kind, "skipped": true});
        let mut rec = match step {
            Step::Site { site: model } => {
                let mut cfg: Value =
                    serde_json::from_str(&native::with_base(&model.to_string(), &base)).expect("site JSON");
                cfg["host"] = json!(host);
                cfg["record"] = json!(true);
                let reply = mock("PUT", &format!("/__mock/sites/{site}"), Some(&cfg.to_string()));
                assert_eq!(reply.status, 200, "mock refused the site of {name}: {}", reply.body);
                steps.push(native::site_step(bodies, model));
                continue;
            }
            // Jackett saves only a config that passes; nothing is forced.
            Step::ForceIfRefused => {
                unsaved |= !saved;
                steps.push(skipped("force"));
                continue;
            }
            Step::Add { force: true } => {
                unsaved = true;
                steps.push(skipped("add"));
                continue;
            }
            Step::Stored | Step::Past => {
                steps.push(skipped(if matches!(step, Step::Stored) { "stored" } else { "past" }));
                continue;
            }
            Step::Search { case, .. } if unsaved && !saved => {
                steps.push(json!({"step": "search", "case": case, "skipped": true}));
                continue;
            }
            Step::Test | Step::Caps | Step::Grab { .. } if unsaved && !saved => {
                steps.push(skipped(match step {
                    Step::Test => "test",
                    Step::Caps => "caps",
                    _ => "grab",
                }));
                continue;
            }
            Step::Add { force: false } | Step::Retry => {
                let reply = j.admin("POST", &format!("/api/v2.0/indexers/{}/config", r.id), Some(&config));
                saved |= reply.status / 100 == 2;
                if reply.status / 100 != 2 {
                    eprintln!(
                        "{name}: config refused ({}): {}",
                        reply.status,
                        reply.body.chars().take(200).collect::<String>()
                    );
                }
                json!({"step": if matches!(step, Step::Retry) { "retry" } else { "add" }, "status": reply.status, "body": if reply.status / 100 == 2 { Value::Null } else { json!(named(&reply.body, j)) }})
            }
            Step::Test => {
                let reply = j.admin("POST", &format!("/api/v2.0/indexers/{}/test", r.id), None);
                json!({"step": "test", "status": reply.status, "body": if reply.status / 100 == 2 { Value::Null } else { json!(named(&reply.body, j)) }})
            }
            Step::Search { case, params } => {
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                let reply = http::get(&feed(&encode(params)), 120).unwrap_or_else(|e| panic!("{case} on {name}: {e}"));
                let body = named(&reply.body, j);
                if reply.status == 200 {
                    last_feed.clone_from(&reply.body);
                }
                // A feed as its items; anything else, and a feed's error element, as its text.
                let items = feed_items(&body);
                json!({"step": "search", "case": case, "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "at": at,
                    "status": reply.status, "headers": kept_headers(&reply),
                    "items": if reply.status == 200 && body.contains("<rss") { json!(items) } else { Value::Null },
                    "body": if reply.status == 200 && body.contains("<rss") { Value::Null } else { json!(kept_error(&body)) }})
            }
            Step::Caps => {
                let reply = http::get(&feed("t=caps"), 30).unwrap_or_else(|e| panic!("caps of {name}: {e}"));
                json!({"step": "caps", "status": reply.status, "headers": kept_headers(&reply), "body": named(&reply.body, j)})
            }
            Step::Grab { item: n } => {
                let links = native::links(&last_feed);
                let Some(link) = links.get(*n) else {
                    steps.push(json!({"step": "grab", "item": n, "missing": true}));
                    continue;
                };
                // A link that is not Jackett's (a magnet): kept as written.
                if !link.starts_with(&j.url("/")) {
                    steps.push(json!({"step": "grab", "item": n, "link": named(link, j)}));
                    continue;
                }
                let (reply, bytes) = http::get_bytes(link, 60).unwrap_or_else(|e| panic!("grab {n} on {name}: {e}"));
                json!({"step": "grab", "item": n, "status": reply.status, "headers": kept_headers(&reply), "body_file": native::keep(bodies, &bytes)})
            }
        };
        std::thread::sleep(native::SETTLE);
        rec["ms"] = json!(started.elapsed().as_millis() as u64);
        rec["upstream"] = json!(native::upstream(&mock_log(&site, seq), bodies, t.request_headers));
        steps.push(rec);
    }
    if native::fixed_api(t.name).is_some() {
        let r = mock("DELETE", &format!("/__mock/sites/{site}"), None);
        assert_eq!(r.status, 200, "mock kept the site of {name}: {}", r.body);
    }
    json!({"name": group.name, "host": host, "base": base, "settings": group.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "steps": steps})
}

pub fn run() -> bool {
    let mut asked: Vec<String> = std::env::args().skip(3).collect();
    let fill = asked.first().is_some_and(|a| a == "--fill-cases");
    if fill {
        asked.remove(0);
    }
    let fresh = std::env::var_os("NATIVE_FRESH").is_some_and(|v| v == "1");
    let dir = golden_dir();
    for a in &asked {
        assert!(
            REFERENCES.iter().any(|r| r.tracker == a),
            "no tracker {a} recorded against Jackett (known: {})",
            REFERENCES.iter().map(|r| r.tracker).collect::<Vec<_>>().join(", ")
        );
    }
    if fill {
        for r in REFERENCES.iter().filter(|r| asked.is_empty() || asked.iter().any(|a| a == r.tracker)) {
            native::fill_cases(&dir, r.tracker, &digest(r), &table(r));
        }
        return true;
    }
    rig::ensure_contained();
    std::fs::create_dir_all(&dir).expect("golden dir");
    let due: Vec<&Reference> = REFERENCES
        .iter()
        .filter(|r| asked.is_empty() || asked.iter().any(|a| a == r.tracker))
        .filter(|r| {
            let kept = std::fs::read_to_string(dir.join(format!("{}.json", r.tracker)))
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok());
            let same = kept.is_some_and(|k| k["digest"] == digest(r).as_str());
            if same && !fresh {
                println!("{}: unchanged (digest), not recorded again", r.tracker);
            }
            fresh || !same
        })
        .collect();
    if due.is_empty() {
        return true;
    }
    let _mock = rig::start_mock();
    // Read before the bodies' folders are emptied: the stored tables' models are among them.
    let tables: Vec<(&Tracker, Vec<Group>)> = due.iter().map(|r| (tracker(r), table(r))).collect();
    let mut stored = std::collections::BTreeMap::new();
    for (r, (_, groups)) in due.iter().zip(&tables) {
        let bodies = dir.join(r.tracker);
        let _ = std::fs::remove_dir_all(&bodies);
        std::fs::create_dir_all(&bodies).expect("bodies dir");
        stored.insert(r.tracker, (digest_of(r, groups), native::cases_doc(groups, &bodies)));
    }
    let hosts = native::hosts(&tables, Phase::Cases);
    let work: Vec<(&Reference, Group)> =
        due.iter().zip(tables).flat_map(|(r, (_, groups))| groups.into_iter().map(move |g| (*r, g))).collect();
    // Groups at one fixed API name would read each other's requests at the mock.
    let threads = if due.iter().any(|r| native::fixed_api(r.tracker).is_some()) {
        1
    } else {
        rig::record_threads(work.len()).min(LANES)
    };
    let lanes = std::sync::Mutex::new((0..threads).collect::<Vec<usize>>());
    let started = Instant::now();
    let done: Vec<Value> = crate::corpus_search::par_map(&work, threads, |(r, g)| {
        let lane = lanes.lock().unwrap().pop().expect("a free lane");
        let data = rig::run_dir().join(format!("jackett-native-{lane}"));
        let t = tracker(r);
        // Names reach the mock through its proxy; the numbered hosts are reached directly.
        let mut j = rig::start_jackett(&data, 9117 + lane as u16, t.api_host.then_some(crate::compare_legacy::PROXY));
        let rec = record_group(&j, r, t, g, &hosts[&format!("{}/{}", t.name, g.name)], &dir.join(r.tracker));
        j.proc.stop();
        lanes.lock().unwrap().push(lane);
        rec
    });
    println!("{} groups in {:.0} s ({threads} at once)", done.len(), started.elapsed().as_secs_f64());
    let version = rig::pin("JACKETT_VERSION");
    for r in &due {
        let groups: Vec<&Value> =
            work.iter().zip(&done).filter(|((wr, _), _)| wr.tracker == r.tracker).map(|(_, d)| d).collect();
        for g in &groups {
            let line: Vec<String> = g["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .filter(|s| s["step"] != "site" && s["skipped"] != true)
                .map(|s| {
                    format!(
                        "{}{}={}/{}",
                        s["step"].as_str().unwrap_or(""),
                        s["case"].as_str().map(|c| format!(":{c}")).unwrap_or_default(),
                        s["status"].as_u64().map_or_else(String::new, |n| n.to_string()),
                        s["upstream"].as_array().map_or(0, Vec::len)
                    )
                })
                .collect();
            println!("{}/{:<12} {}", r.tracker, g["name"].as_str().unwrap_or(""), line.join(" "));
        }
        let doc = json!({"jackett": version, "tracker": r.tracker, "id": r.id, "digest": stored[r.tracker].0, "groups": groups, "cases": stored[r.tracker].1});
        std::fs::write(
            dir.join(format!("{}.json", r.tracker)),
            serde_json::to_string_pretty(&doc).expect("json") + "\n",
        )
        .expect("write golden");
    }
    println!("\nJackett's answers are in {}", dir.display());
    true
}
