//! `cargo xt compare syncmore`: what the pinned Prowlarr's application sync writes into the
//! pinned Lidarr, Whisparr and Readarr, recorded as `cargo xt compare sync` records it for Sonarr and
//! Radarr (`compare_sync::record`, from the scenario stored in the golden).
//!
//! `cargo xt compare sync` settled the rules that do not depend on the app (levels, tags, adoption,
//! names); this run records what does: each app's API root (Lidarr's is v1), its entries' fields
//! (Lidarr's and Readarr's discography seed time, Whisparr's own), the categories each syncs, the
//! app test, and that the rules hold the same. The sites' caps cover audio, XXX, TV only (none of
//! the apps'), all of them but books, Usenet with audio and XXX, and books.

use crate::rig;

pub fn run() -> bool {
    crate::compare_sync::record("syncmore", "sync/syncmore.json", rig::Range::SyncMore)
}

/// Prowlarr's recorded sync to Lidarr, Whisparr and Readarr (the golden of [`run`]) replayed through
/// dredgr's planner as `compare sync`'s is (`compare_sync::replay`, the same rules and declared
/// differences), each app's entries built from its own recorded indexer schema.
#[cfg(test)]
mod replay {
    use dredgr_server::sync::{AppKind, Indexer, Level, Profile};

    use crate::compare_sync::replay::{golden, steps};

    #[test]
    fn prowlarrs_sync_to_lidarr_whisparr_and_readarr_plans_the_same_writes() {
        let golden = golden("syncmore.json", "syncmore");
        let schema = |app: &str| {
            golden["app_indexer_schema"][app].as_array().unwrap_or_else(|| panic!("{app}'s indexer schema")).clone()
        };
        let schemas = [schema("lidarr"), schema("whisparr"), schema("readarr")];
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
            "syncbook" => {
                (ix.seed_ratio, ix.seed_time, ix.pack_seed_time, ix.minimum_seeders) =
                    (Some(3.0), Some(45), Some(75), Some(4))
            }
            _ => {}
        };
        let apps = ["lidarr", "whisparr", "readarr"];
        let (compared, targets) = steps(&golden, apps, schemas, &[1, 2], added, |label, w| match label {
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
            "indexer 10 added (books)" => w.add(10),
            "indexer 10's seed settings changed" => (w.ix(10).seed_time, w.ix(10).pack_seed_time) = (None, Some(30)),
            "readarr added (full sync)" => w.apps[2] = Some(w.app(AppKind::Readarr)),
            "readarr's entry for indexer 10 edited in readarr, then a full sync"
            | "the applications Prowlarr holds" => {}
            other => panic!("a step this replay does not know: {other} (re-recorded? model it here)"),
        });
        assert!(
            compared >= 22,
            "{compared} writes compared: every POST and PUT of the golden but the rename of the user's own entry in Lidarr, whose name dredgr keeps"
        );
        assert!(targets >= 42, "{targets} steps' targets compared");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::rig;

    #[test]
    fn the_feeds_cover_their_caps() {
        let golden = crate::compare_sync::replay::golden("syncmore.json", "syncmore");
        for ix in golden["scenario"]["indexers"].as_array().expect("indexers") {
            let caps = ix["mock"]["routes"][0]["body"].as_str().expect("caps");
            let feed = ix["mock"]["fallback"]["body"].as_str().expect("feed");
            let ids = |text: &str, tags: &[&str]| -> Vec<String> {
                let mut ids: Vec<String> = tags
                    .iter()
                    .flat_map(|t| text.split(*t).skip(1).filter_map(|p| p.split('"').next()).map(str::to_string))
                    .collect();
                ids.sort();
                ids.dedup();
                ids
            };
            let in_caps = ids(caps, &["<category id=\"", "<subcat id=\""]);
            assert!(!in_caps.is_empty(), "{}: no categories", ix["site"]);
            assert_eq!(ids(feed, &["name=\"category\" value=\""]), in_caps, "{}", ix["site"]);
        }
    }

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
        for app in ["lidarr", "whisparr", "readarr"] {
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
