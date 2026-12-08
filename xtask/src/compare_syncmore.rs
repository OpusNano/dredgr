//! `cargo xt compare syncmore`: what the pinned Prowlarr's application sync writes into the
//! pinned Lidarr and Whisparr, recorded as golden data for dredgr's sync of those
//! two apps, as `cargo xt compare sync` records it for Sonarr and Radarr.
//!
//! `cargo xt compare sync` settled the rules that do not depend on the app (levels, tags, adoption,
//! names); this run records what does: each app's API root (Lidarr's is v1), its entries' fields
//! (Lidarr's discography seed time, Whisparr's own), the categories each syncs, the app test, and
//! that the rules hold the same. The mock serves Generic Torznab and Newznab sites whose caps cover
//! audio, XXX, TV only (neither app's), all of them, and Usenet with audio and XXX. Prowlarr gets
//! an indexer for each (seed settings on the audio site, one added disabled); Lidarr already holds
//! two Torznab entries a user made (one at Prowlarr's feed URL, one straight at a site). Then: the
//! apps added; an indexer renamed, disabled and enabled, given a sync profile, new seed settings,
//! deleted; an entry edited and one deleted in the app followed by a full sync; a full sync with
//! nothing changed; "add and remove only" with an indexer added; app tags; narrower sync
//! categories; an app removed.
//!
//! Prowlarr reaches each app through `compare sync`'s logging proxy, so every request it sends an
//! app is recorded with its body; each step settles as that recording's do. Written to
//! `verify/golden/<prowlarr>/sync/syncmore.json`, API keys replaced by `{PROWLARR_KEY}`,
//! `{LIDARR_KEY}` and `{WHISPARR_KEY}`. Nothing leaves loopback; the run happens inside the rig
//! namespace.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::arr::{self, api};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_sync::{
    Category, Generic, Log, PROWLARR_URL, Proxy, SITE_KEY, caps_from, entry, layout, set_field, settle, user_entry,
};
use crate::rig::{self, Arr};

/// The two apps, in the order the steps use them: the first plays Sonarr's part in
/// `compare sync` (the user's own entries, tags), the second Radarr's (add and remove only,
/// narrower categories).
pub(crate) const APPS: [&str; 2] = ["lidarr", "whisparr"];

/// Prowlarr's implementation name of an app.
pub(crate) fn implementation(app: &str) -> &'static str {
    match app {
        "lidarr" => "Lidarr",
        "whisparr" => "Whisparr",
        other => panic!("{other}"),
    }
}

/// The proxy port in front of an app (Prowlarr's `baseUrl` for it), and the app's own.
pub(crate) fn ports(app: &str) -> (u16, u16) {
    match app {
        "lidarr" => (18686, 8686),
        "whisparr" => (16969, 6969),
        other => panic!("{other}"),
    }
}

/// The Generic sites, Prowlarr's ids 3 on in this order: 3 syncmusic (seed settings, priority
/// 10), 4 syncxxx (seed settings), 5 synctvonly (neither app's categories), 6 syncnzb (Usenet,
/// audio and XXX), 7 syncall, 8 syncoff (added disabled), 9 syncnew (a later step).
pub(crate) fn sites() -> Vec<Generic> {
    let audio: Category = (3000, "Audio", &[(3010, "MP3"), (3040, "Lossless")]);
    let xxx: Category = (6000, "XXX", &[(6010, "DVD"), (6040, "x264")]);
    let tv: Category = (5000, "TV", &[(5040, "HD")]);
    let movies: Category = (2000, "Movies", &[(2040, "HD")]);
    let all = [movies, audio, tv, xxx];
    let tz = |cats: &[Category]| caps_from("tzcaps-all.xml", cats);
    let site = |name, implementation, caps| Generic { name, implementation, caps };
    vec![
        site("syncmusic", "Torznab", tz(&[audio])),
        site("syncxxx", "Torznab", tz(&[xxx])),
        site("synctvonly", "Torznab", tz(&[tv])),
        site("syncnzb", "Newznab", caps_from("nzcaps-main.xml", &[audio, xxx])),
        site("syncall", "Torznab", tz(&all)),
        site("syncoff", "Torznab", tz(&all)),
        site("syncnew", "Torznab", tz(&all)),
    ]
}

/// A release title an app's parser takes for its kind of category.
fn title(cat: u32, n: usize) -> String {
    match cat / 1000 {
        3 => format!("Sync Artist {n} - Sync Album (2024) [FLAC]"),
        6 => format!("SyncSite.24.01.0{n}.Sync.Scene.XXX.1080p.MP4-GRP"),
        5 => format!("Sync Show S01E0{n} 1080p WEB h264-GRP"),
        _ => format!("Sync Movie {n} 2024 1080p WEB h264-GRP"),
    }
}

/// The site's feed: one release in each category of its caps (its parents and subcategories).
/// Lidarr and Whisparr refuse an entry whose test search finds nothing in the entry's
/// categories, `forceSave` or not (Sonarr and Radarr took `compare sync`'s TV and movie feed for
/// any).
pub(crate) fn feed(g: &Generic) -> String {
    let usenet = g.implementation == "Newznab";
    let ns = if usenet { "newznab" } else { "torznab" };
    let mut cats: Vec<u32> = Vec::new();
    for tag in ["<category id=\"", "<subcat id=\""] {
        for part in g.caps.split(tag).skip(1) {
            if let Some(id) = part.split('"').next().and_then(|i| i.parse().ok()) {
                cats.push(id);
            }
        }
    }
    cats.sort_unstable();
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:{ns}=\"{}\">\n<channel>\n<title>{}</title>\n<link>http://tracker.invalid/</link>\n",
        if usenet {
            "http://www.newznab.com/DTD/2010/feeds/attributes/"
        } else {
            "http://torznab.com/schemas/2015/feed"
        },
        g.name
    );
    let (ext, kind) = if usenet { ("nzb", "application/x-nzb") } else { ("torrent", "application/x-bittorrent") };
    for (n, cat) in cats.iter().enumerate() {
        let n = n + 1;
        out += &format!(
            "<item>\n  <title>{}</title>\n  <guid>http://tracker.invalid/details/{n}</guid>\n  <link>http://tracker.invalid/download/{n}.{ext}</link>\n  <pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate>\n  <enclosure url=\"http://tracker.invalid/download/{n}.{ext}\" length=\"{}\" type=\"{kind}\"/>\n  <{ns}:attr name=\"category\" value=\"{cat}\"/>\n  <{ns}:attr name=\"size\" value=\"{}\"/>\n",
            title(*cat, n),
            n * 100_000_000,
            n * 100_000_000
        );
        if !usenet {
            out += &format!(
                "  <torznab:attr name=\"seeders\" value=\"{}\"/>\n  <torznab:attr name=\"peers\" value=\"{}\"/>\n",
                10 + n,
                12 + n
            );
        }
        out += "</item>\n";
    }
    out + "</channel>\n</rss>\n"
}

/// The mock site of `g`: its caps at `api?t=caps`, [`feed`] to everything else.
pub(crate) fn mock_site(g: &Generic) -> Value {
    let query = if g.implementation == "Newznab" { format!("t=caps&apikey={SITE_KEY}") } else { "t=caps".to_string() };
    json!({"kind": "xml", "total": 0, "record": true,
        "routes": [{"path": "api", "query": query, "content_type": "application/xml", "body": g.caps}],
        "fallback": {"status": 200, "content_type": crate::compare_newznab::RSS, "body": feed(g)}})
}

pub(crate) fn site_url(n: usize, name: &str) -> String {
    rig::Range::SyncMore.site_url(n + 1, name)
}

struct Run {
    key: String,
    apps: Vec<Arr>,
    log: Log,
    steps: Vec<Value>,
    /// Each app's entries as last recorded: a step records them only when they changed.
    last: Vec<Value>,
}

impl Run {
    fn prowlarr(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let text = body.map(Value::to_string);
        let r = api(&rig::prowlarr_url(""), &self.key, method, path, text.as_deref());
        (
            r.status,
            serde_json::from_str(&r.body).unwrap_or_else(|_| json!(r.body.chars().take(1500).collect::<String>())),
        )
    }

    fn app(&self, name: &str) -> &Arr {
        self.apps.iter().find(|a| a.name == name).unwrap_or_else(|| panic!("{name}"))
    }

    /// The app's indexer entries as recorded (`compare_sync::entry`).
    fn entries(&self, name: &str) -> Value {
        let app = self.app(name);
        let list = api(&app.url(""), &app.key, "GET", &format!("{}/indexer", app.api()), None).json();
        Value::Array(list.as_array().expect("indexer list").iter().map(entry).collect())
    }

    /// One step, recorded as `compare sync`'s are (`compare_sync::Run::step`).
    fn step(&mut self, label: &str, act: impl FnOnce(&mut Run, &mut Vec<Value>)) {
        let from = self.log.lock().expect("log").len();
        let mark = log_mark();
        let mut actions = Vec::new();
        act(self, &mut actions);
        let settled = settle(&self.key, &self.log);
        let sent: Vec<Value> = self.log.lock().expect("log")[from..].to_vec();
        let hits: Vec<String> = mock_log_since(mark)
            .iter()
            .map(|e| format!("{} {}", e["site"].as_str().unwrap_or("?"), e["uri"].as_str().unwrap_or("?")))
            .collect();
        let (_, health) = self.prowlarr("GET", "/api/v1/health", None);
        let health: Vec<Value> = health
            .as_array()
            .map(|a| {
                a.iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect()
            })
            .unwrap_or_default();
        eprintln!(
            "{label}: settled after {:.1} s; {} request(s) to the apps ({}); {} at the mock",
            settled.as_secs_f64(),
            sent.len(),
            sent.iter()
                .map(|s| format!(
                    "{} {} {} -> {}",
                    s["app"].as_str().unwrap_or(""),
                    s["method"].as_str().unwrap_or(""),
                    s["path"].as_str().unwrap_or(""),
                    s["status"]
                ))
                .collect::<Vec<_>>()
                .join("; "),
            hits.len(),
        );
        for s in sent.iter().filter(|s| s["status"].as_u64().is_some_and(|c| c >= 400)) {
            eprintln!(
                "  {} {} {} -> {}: {}",
                s["app"].as_str().unwrap_or(""),
                s["method"].as_str().unwrap_or(""),
                s["path"].as_str().unwrap_or(""),
                s["status"],
                s["refusal"]
            );
        }
        let mut record = json!({"step": label, "actions": actions, "settled_ms": settled.as_millis() as u64, "sent_to_apps": sent, "mock_requests": hits, "health": health});
        for (n, name) in APPS.iter().enumerate() {
            let now = self.entries(name);
            eprintln!(
                "  {name}: {}",
                now.as_array()
                    .map(|a| a
                        .iter()
                        .map(|e| e["name"].as_str().unwrap_or("?").to_string())
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default()
            );
            record[*name] = if now == self.last[n] {
                json!("unchanged")
            } else {
                self.last[n] = now.clone();
                now
            };
        }
        self.steps.push(record);
    }
}

/// An action through Prowlarr's API, recorded with its answer (`compare_sync::act`'s record).
fn act(run: &Run, actions: &mut Vec<Value>, method: &str, path: &str, body: Option<Value>) -> Value {
    let (status, answer) = run.prowlarr(method, path, body.as_ref());
    eprintln!("  {method} {path} -> {status}");
    let kept = match &answer {
        Value::Object(o) if o.contains_key("implementation") => {
            json!({"id": o.get("id"), "name": o.get("name"), "enable": o.get("enable"), "syncLevel": o.get("syncLevel"), "appProfileId": o.get("appProfileId"), "tags": o.get("tags"), "priority": o.get("priority")})
        }
        Value::Object(o) if o.contains_key("message") => json!({"message": o["message"]}),
        other => other.clone(),
    };
    actions.push(json!({"via": "prowlarr", "method": method, "path": path, "status": status, "answer": kept}));
    answer
}

/// An action through an app's own API (as its user would), recorded with its status.
fn act_app(run: &Run, actions: &mut Vec<Value>, app: &str, method: &str, path: &str, body: Option<Value>) -> Value {
    let a = run.app(app);
    let r = api(&a.url(""), &a.key, method, path, body.as_ref().map(Value::to_string).as_deref());
    eprintln!("  {app} {method} {path} -> {}", r.status);
    let request = body.as_ref().map(entry);
    actions.push(json!({"via": app, "method": method, "path": path, "request": request, "status": r.status}));
    serde_json::from_str(&r.body).unwrap_or(Value::Null)
}

fn edit_indexer(run: &Run, actions: &mut Vec<Value>, id: u64, change: impl FnOnce(&mut Value)) {
    let (status, mut item) = run.prowlarr("GET", &format!("/api/v1/indexer/{id}"), None);
    assert_eq!(status, 200, "indexer {id}: {item}");
    change(&mut item);
    let answer = act(run, actions, "PUT", &format!("/api/v1/indexer/{id}?forceSave=true"), Some(item));
    assert_eq!(answer["id"].as_u64(), Some(id), "editing indexer {id}: {answer}");
}

fn edit_app(run: &Run, actions: &mut Vec<Value>, id: u64, change: impl FnOnce(&mut Value)) {
    let (status, mut item) = run.prowlarr("GET", &format!("/api/v1/applications/{id}"), None);
    assert_eq!(status, 200, "application {id}: {item}");
    change(&mut item);
    let answer = act(run, actions, "PUT", &format!("/api/v1/applications/{id}"), Some(item));
    assert_eq!(answer["id"].as_u64(), Some(id), "editing application {id}: {answer}");
}

/// The app's entry for Prowlarr's indexer `id` (its feed URL ends in `/{id}/`).
fn app_entry_for(run: &Run, app: &str, id: u64) -> Value {
    let a = run.app(app);
    let list = api(&a.url(""), &a.key, "GET", &format!("{}/indexer", a.api()), None).json();
    let suffix = format!("{PROWLARR_URL}/{id}/");
    list.as_array()
        .and_then(|l| {
            l.iter().find(|e| {
                e["fields"]
                    .as_array()
                    .is_some_and(|f| f.iter().any(|f| f["name"] == "baseUrl" && f["value"] == suffix.as_str()))
            })
        })
        .cloned()
        .unwrap_or_else(|| panic!("{app} has no entry for Prowlarr's indexer {id}"))
}

fn full_sync(run: &Run, actions: &mut Vec<Value>) {
    act(run, actions, "POST", "/api/v1/command", Some(json!({"name": "ApplicationIndexerSync"})));
}

/// The Torznab and Newznab entries of an app's indexer schema, each field as name and value.
fn indexer_schema(app: &Arr) -> Value {
    let schema = api(&app.url(""), &app.key, "GET", &format!("{}/indexer/schema", app.api()), None).json();
    let kept = schema
        .as_array()
        .expect("indexer schema")
        .iter()
        .filter(|i| matches!(i["implementation"].as_str(), Some("Torznab" | "Newznab")))
        .map(entry)
        .collect();
    Value::Array(kept)
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/sync"));

    // The Cardigann bench sites of `cargo xt arr` (Prowlarr's indexers 1 and 2: movies and TV,
    // neither app's), then the generic ones (3 on).
    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let generic = sites();
    for g in &generic {
        set_site(g.name, mock_site(g));
    }
    let prowlarr = arr::start_prowlarr(&cardigann);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/indexer/schema", None)
        .json()
        .as_array()
        .cloned()
        .expect("schema array");
    let app_schema = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/applications/schema", None).json();
    let profiles = api(&rig::prowlarr_url(""), &key, "GET", "/api/v1/appprofile", None).json();

    let log: Log = Arc::default();
    let mut apps = Vec::new();
    for name in APPS {
        let (proxy, port) = ports(name);
        Proxy::start(name, proxy, port, Arc::clone(&log));
        apps.push(rig::start_arr(name, &rig::run_dir().join(format!("syncmore/{name}")), true));
    }
    eprintln!(
        "{}",
        apps.iter().map(|a| format!("{} {}", a.name, a.version)).collect::<Vec<_>>().join(" and ") + " are up"
    );
    let app_indexer_schema: Value =
        apps.iter().map(|a| (a.name.to_string(), indexer_schema(a))).collect::<serde_json::Map<_, _>>().into();
    let mut run = Run { key: key.clone(), apps, log, steps: Vec::new(), last: vec![Value::Null; APPS.len()] };
    let [first, second] = APPS;

    let add_generic = |run: &Run, actions: &mut Vec<Value>, n: usize| {
        let g = &generic[n];
        let key = (g.implementation == "Newznab").then_some(SITE_KEY);
        let mut item =
            crate::compare_newznab::generic_item(&schema, g.implementation, g.name, &site_url(n, g.name), key, None);
        if g.name == "syncmusic" {
            item["priority"] = json!(10);
            set_field(&mut item, "torrentBaseSettings.seedRatio", json!(2.5));
            set_field(&mut item, "torrentBaseSettings.seedTime", json!(60));
            set_field(&mut item, "torrentBaseSettings.packSeedTime", json!(120));
            set_field(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(3));
        }
        if g.name == "syncxxx" {
            set_field(&mut item, "torrentBaseSettings.seedRatio", json!(1.5));
            set_field(&mut item, "torrentBaseSettings.seedTime", json!(30));
            set_field(&mut item, "torrentBaseSettings.packSeedTime", json!(90));
            set_field(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(2));
        }
        if g.name == "syncoff" {
            item["enable"] = json!(false);
        }
        let answer = act(run, actions, "POST", "/api/v1/indexer?forceSave=true", Some(item));
        assert_eq!(answer["id"].as_u64(), Some(n as u64 + 3), "Prowlarr's id for {}: {answer}", g.name);
    };
    run.step("indexers added, no apps yet", |run, actions| {
        for n in 0..6 {
            add_generic(run, actions, n);
        }
    });
    run.step(&format!("the user's own entries in {first}"), |run, actions| {
        let entries = [("Mine (Prowlarr)", format!("{PROWLARR_URL}/7/"), run.key.clone(), vec![3000, 3010]), ("Direct", site_url(4, "syncall"), String::new(), vec![3000])];
        for (name, url, key, cats) in entries {
            let app = run.app(first);
            let (request, status) = user_entry(app, name, &url, &key, &cats);
            actions.push(json!({"via": first, "method": "POST", "path": format!("{}/indexer?forceSave=true", app.api()), "request": request, "status": status}));
        }
    });
    let app_item = |app: &Arr| -> Value {
        let implementation = implementation(app.name);
        let mut item = app_schema
            .as_array()
            .and_then(|a| a.iter().find(|i| i["implementation"] == implementation))
            .unwrap_or_else(|| panic!("{implementation} in Prowlarr's schema"))
            .clone();
        item["name"] = json!(implementation);
        item["syncLevel"] = json!("fullSync");
        set_field(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut item, "baseUrl", json!(format!("http://127.0.0.1:{}", ports(app.name).0)));
        set_field(&mut item, "apiKey", json!(app.key));
        item
    };
    for (n, name) in APPS.iter().enumerate() {
        let item = app_item(run.app(name));
        run.step(&format!("{name} added (full sync)"), |run, actions| {
            let a = act(run, actions, "POST", "/api/v1/applications", Some(item));
            assert_eq!(a["id"].as_u64(), Some(n as u64 + 1), "{name}: {a}");
        });
    }
    run.step("indexer 3 renamed, priority 5", |run, actions| {
        edit_indexer(run, actions, 3, |i| {
            i["name"] = json!("syncmusic renamed");
            i["priority"] = json!(5);
        });
    });
    run.step("indexer 4 disabled", |run, actions| edit_indexer(run, actions, 4, |i| i["enable"] = json!(false)));
    run.step("indexer 4 enabled again", |run, actions| edit_indexer(run, actions, 4, |i| i["enable"] = json!(true)));
    run.step("sync profile on indexer 7 (interactive only, 7 seeders)", |run, actions| {
        let p = act(run, actions, "POST", "/api/v1/appprofile", Some(json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7})));
        let profile = p["id"].as_u64().expect("profile id");
        edit_indexer(run, actions, 7, |i| i["appProfileId"] = json!(profile));
    });
    run.step("indexer 3's seed settings changed", |run, actions| {
        edit_indexer(run, actions, 3, |i| {
            set_field(i, "torrentBaseSettings.seedRatio", json!(1.0));
            set_field(i, "torrentBaseSettings.seedTime", Value::Null);
            set_field(i, "torrentBaseSettings.packSeedTime", json!(30));
            set_field(i, "torrentBaseSettings.appMinimumSeeders", Value::Null);
        });
    });
    run.step("indexer 6 deleted", |run, actions| {
        act(run, actions, "DELETE", "/api/v1/indexer/6", None);
    });
    run.step(&format!("{first}'s entry for indexer 3 edited in {first}, then a full sync"), |run, actions| {
        let mut e = app_entry_for(run, first, 3);
        let id = e["id"].as_u64().expect("id");
        e["name"] = json!(format!("edited in {first}"));
        e["priority"] = json!(50);
        e["enableRss"] = json!(false);
        set_field(&mut e, "categories", json!([3040]));
        let path = format!("{}/indexer/{id}?forceSave=true", run.app(first).api());
        act_app(run, actions, first, "PUT", &path, Some(e));
        full_sync(run, actions);
    });
    run.step(&format!("{second}'s entry for indexer 4 deleted in {second}, then a full sync"), |run, actions| {
        let id = app_entry_for(run, second, 4)["id"].as_u64().expect("id");
        let path = format!("{}/indexer/{id}", run.app(second).api());
        act_app(run, actions, second, "DELETE", &path, None);
        full_sync(run, actions);
    });
    run.step("a full sync with nothing changed", |run, actions| full_sync(run, actions));
    run.step(&format!("{second} set to add and remove only"), |run, actions| {
        edit_app(run, actions, 2, |a| a["syncLevel"] = json!("addOnly"))
    });
    // Apart, as in `compare sync`: the two in one step make Prowlarr run two syncs at once, and
    // one wrote indexer 9's feed URL into indexer 7's entry in Lidarr.
    run.step("add and remove only: indexer 7 renamed", |run, actions| {
        edit_indexer(run, actions, 7, |i| i["name"] = json!("syncall renamed"))
    });
    run.step("add and remove only: indexer 9 added", |run, actions| add_generic(run, actions, 6));
    run.step(&format!("{first} tagged"), |run, actions| {
        let t = act(run, actions, "POST", "/api/v1/tag", Some(json!({"label": "synced"})));
        let tag = t["id"].as_u64().expect("tag id");
        edit_app(run, actions, 1, |a| a["tags"] = json!([tag]));
    });
    run.step(&format!("{first} tagged: indexer 3 given its tag, a full sync"), |run, actions| {
        let (_, tags) = run.prowlarr("GET", "/api/v1/tag", None);
        let tag = tags
            .as_array()
            .and_then(|a| a.iter().find(|t| t["label"] == "synced"))
            .and_then(|t| t["id"].as_u64())
            .expect("tag");
        edit_indexer(run, actions, 3, |i| i["tags"] = json!([tag]));
        full_sync(run, actions);
    });
    run.step(&format!("{second}: full sync, sync categories 6040 only"), |run, actions| {
        edit_app(run, actions, 2, |a| {
            a["syncLevel"] = json!("fullSync");
            set_field(a, "syncCategories", json!([6040]));
        });
    });
    run.step(&format!("{second} removed from Prowlarr"), |run, actions| {
        act(run, actions, "DELETE", "/api/v1/applications/2", None);
    });

    let kept_schema: Vec<Value> = app_schema
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|i| APPS.iter().any(|n| i["implementation"] == implementation(n)))
                .map(|i| json!({"implementation": i["implementation"], "syncLevel": i["syncLevel"], "fields": i["fields"].as_array().map(|f| f.iter().map(|f| json!({"name": f["name"], "value": f.get("value").cloned().unwrap_or(Value::Null)})).collect::<Vec<_>>())}))
                .collect()
        })
        .unwrap_or_default();
    let sites: Vec<Value> = cardigann
        .iter()
        .map(|s| json!({"prowlarr_id": s.id, "name": s.name, "kind": format!("cardigann {}", s.kind), "url": s.url}))
        .chain(generic.iter().enumerate().map(|(n, g)| json!({"prowlarr_id": n + 3, "name": g.name, "kind": g.implementation, "url": site_url(n, g.name), "caps": g.caps})))
        .collect();
    let mut doc = json!({"prowlarr": version, "prowlarr_url": PROWLARR_URL});
    for a in &run.apps {
        doc[a.name] = json!(a.version);
    }
    doc["app_schema"] = json!(kept_schema);
    doc["app_indexer_schema"] = app_indexer_schema;
    doc["app_profiles"] = profiles;
    doc["sites"] = json!(sites);
    doc["steps"] = json!(run.steps);
    let mut text = String::new();
    layout(&doc, 0, &mut text);
    let mut text = text.replace(&key, "{PROWLARR_KEY}");
    for a in &run.apps {
        text = text.replace(&a.key, &format!("{{{}_KEY}}", a.name.to_uppercase()));
    }
    std::fs::create_dir_all(&dir).expect("golden dir");
    std::fs::write(dir.join("syncmore.json"), text + "\n").expect("write golden");
    eprintln!("\nwritten to {}", dir.join("syncmore.json").display());
    true
}

/// Prowlarr's recorded sync to Lidarr and Whisparr (the golden of [`run`]) replayed through
/// dredgr's planner as `compare sync`'s is (`compare_sync::replay`, the same rules and declared
/// differences), each app's entries built from its own recorded indexer schema.
#[cfg(test)]
mod replay {
    use dredgr_server::sync::{AppKind, Indexer, Level, Profile};

    use crate::compare_sync::replay::{golden, steps};

    #[test]
    fn prowlarrs_sync_to_lidarr_and_whisparr_plans_the_same_writes() {
        let golden = golden("syncmore.json", "syncmore");
        let schema = |app: &str| {
            golden["app_indexer_schema"][app].as_array().unwrap_or_else(|| panic!("{app}'s indexer schema")).clone()
        };
        let schemas = [schema("lidarr"), schema("whisparr")];
        let added = |ix: &mut Indexer| match ix.name.as_str() {
            "syncmusic" => {
                ix.priority = 10;
                (ix.seed_ratio, ix.seed_time, ix.pack_seed_time, ix.minimum_seeders) =
                    (Some(2.5), Some(60), Some(120), Some(3));
            }
            "syncxxx" => {
                (ix.seed_ratio, ix.seed_time, ix.pack_seed_time, ix.minimum_seeders) =
                    (Some(1.5), Some(30), Some(90), Some(2))
            }
            "syncoff" => ix.enabled = false,
            _ => {}
        };
        let compared = steps(&golden, ["lidarr", "whisparr"], schemas, &[1, 2], added, |label, w| match label {
            "indexers added, no apps yet" => (3..=8).for_each(|id| w.add(id)),
            "the user's own entries in lidarr" => {}
            "lidarr added (full sync)" => w.apps[0] = Some(w.app(AppKind::Lidarr)),
            "whisparr added (full sync)" => w.apps[1] = Some(w.app(AppKind::Whisparr)),
            "indexer 3 renamed, priority 5" => {
                let i = w.ix(3);
                (i.name, i.priority) = ("syncmusic renamed".into(), 5);
            }
            "indexer 4 disabled" => w.disable(4),
            "indexer 4 enabled again" => w.enable(4),
            "sync profile on indexer 7 (interactive only, 7 seeders)" => {
                w.ix(7).profile = Profile { rss: false, automatic: false, interactive: true, minimum_seeders: 7 }
            }
            "indexer 3's seed settings changed" => {
                let i = w.ix(3);
                (i.seed_ratio, i.seed_time, i.pack_seed_time, i.minimum_seeders) = (Some(1.0), None, Some(30), None);
            }
            "indexer 6 deleted" => w.indexers.retain(|i| i.id != 6),
            "lidarr's entry for indexer 3 edited in lidarr, then a full sync"
            | "whisparr's entry for indexer 4 deleted in whisparr, then a full sync"
            | "a full sync with nothing changed" => {}
            "whisparr set to add and remove only" => w.apps[1].as_mut().expect("whisparr").level = Level::AddOnly,
            "add and remove only: indexer 7 renamed" => w.ix(7).name = "syncall renamed".into(),
            "add and remove only: indexer 9 added" => w.add(9),
            "lidarr tagged" => w.apps[0].as_mut().expect("lidarr").tags = vec![1],
            "lidarr tagged: indexer 3 given its tag, a full sync" => w.ix(3).tags = vec![1],
            "whisparr: full sync, sync categories 6040 only" => {
                let a = w.apps[1].as_mut().expect("whisparr");
                (a.level, a.sync_categories) = (Level::Full, vec![6040]);
            }
            "whisparr removed from Prowlarr" => w.apps[1] = None,
            other => panic!("a step this replay does not know: {other} (re-recorded? model it here)"),
        });
        assert!(
            compared >= 19,
            "{compared} writes compared: every POST and PUT of the golden but the rename of the user's own entry in Lidarr, whose name dredgr keeps"
        );
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// Each site's feed holds a release in every category of its caps.
    #[test]
    fn the_feeds_cover_their_caps() {
        for g in super::sites() {
            let feed = super::feed(&g);
            for want in ["3000", "3040", "6040", "5040", "2040"] {
                let in_caps = g.caps.contains(&format!("id=\"{want}\""));
                assert_eq!(
                    feed.contains(&format!("name=\"category\" value=\"{want}\"")),
                    in_caps,
                    "{}: {want}",
                    g.name
                );
            }
        }
    }

    use crate::rig;

    /// The recorded golden: keys scrubbed, every step with both apps' entries (a list, or
    /// "unchanged" after a list).
    #[test]
    fn the_golden_is_scrubbed_and_complete() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/sync/syncmore.json"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare syncmore`", path.display()));
        let hex_run = text.as_bytes().split(|b| !b.is_ascii_hexdigit()).map(<[u8]>::len).max().unwrap_or(0);
        assert!(hex_run < 32, "a {hex_run}-digit hex run in the golden: an API key left in?");
        assert!(
            text.contains("{PROWLARR_KEY}"),
            "Prowlarr's key is written into the apps' entries: its placeholder must be there"
        );
        let doc: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(doc["prowlarr"], version.as_str());
        let steps = doc["steps"].as_array().expect("steps");
        assert!(steps.len() >= 15, "{} steps", steps.len());
        for app in super::APPS {
            let mut seen = false;
            for s in steps {
                match &s[app] {
                    Value::Array(_) => seen = true,
                    Value::String(u) if u == "unchanged" => {
                        assert!(seen, "{app}: \"unchanged\" before any list in {}", s["step"])
                    }
                    other => panic!("{app} in {}: {other}", s["step"]),
                }
            }
        }
    }
}
