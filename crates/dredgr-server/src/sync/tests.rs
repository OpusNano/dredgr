//! The planner's rules one by one; Prowlarr's recorded sync replayed through it is
//! `xtask compare_sync::replay`.

use super::*;

const URL: &str = "http://127.0.0.1:9696";

fn sonarr() -> App {
    App {
        kind: AppKind::Sonarr,
        level: Level::Full,
        dredgr_url: URL.into(),
        api_key: "key".into(),
        sync_categories: vec![5000, 5030, 5040],
        anime_categories: vec![5070],
        anime_standard_format_search: true,
        reject_blocklisted: false,
        tags: vec![],
    }
}

fn radarr() -> App {
    App { kind: AppKind::Radarr, sync_categories: vec![2000, 2040], anime_categories: vec![], ..sonarr() }
}

fn indexer(id: u64, categories: &[u32]) -> Indexer {
    Indexer {
        id,
        name: format!("ix{id}"),
        enabled: true,
        protocol: Protocol::Torrent,
        priority: 25,
        categories: Some(categories.to_vec()),
        tags: vec![],
        profile: Profile::default(),
        minimum_seeders: None,
        seed_ratio: None,
        seed_time: None,
        pack_seed_time: None,
    }
}

/// The app's schema entry for `implementation`: Sonarr 4's Torznab fields (Newznab: the first
/// seven), each with a label as the app's schema has, and an app-only field.
fn template(implementation: &str) -> Value {
    let names: &[&str] = &[
        "baseUrl",
        "apiPath",
        "apiKey",
        "categories",
        "animeCategories",
        "animeStandardFormatSearch",
        "additionalParameters",
        "multiLanguages",
        "minimumSeeders",
        "seedCriteria.seedRatio",
        "seedCriteria.seedTime",
        "seedCriteria.seasonPackSeedTime",
        "rejectBlocklistedTorrentHashesWhileGrabbing",
    ];
    let n = if implementation == "Newznab" { 8 } else { names.len() };
    let fields: Vec<Value> = names[..n].iter().map(|f| json!({"name": f, "label": f, "value": null})).collect();
    json!({"name": "", "implementation": implementation, "configContract": format!("{implementation}Settings"), "enableRss": true, "enableAutomaticSearch": true,
        "enableInteractiveSearch": true, "priority": 25, "infoLink": "https://wiki", "presets": [], "fields": fields})
}

fn schema() -> Vec<Value> {
    vec![template("Newznab"), template("Torznab")]
}

/// The entry `plan` would add for `ix`, as the app then lists it: with an id and the key masked.
fn listed(app: &App, ix: &Indexer, id: u64) -> Value {
    let p = plan(app, std::slice::from_ref(ix), &[], &schema(), &[]);
    let Some(Op::Add { mut entry, .. }) = p.ops.into_iter().next() else { panic!("no add for {}", ix.id) };
    entry["id"] = json!(id);
    for f in entry["fields"].as_array_mut().expect("fields") {
        if f["name"] == "apiKey" {
            f["value"] = json!("********");
        }
    }
    entry
}

fn value(entry: &Value, name: &str) -> Value {
    field(entry, name).cloned().unwrap_or_else(|| panic!("no field {name} in {entry}"))
}

#[test]
fn a_new_entry_is_the_apps_schema_entry_with_dredgrs_values() {
    let mut ix = indexer(3, &[5000, 5040, 5070, 2000, 100_123]);
    ix.minimum_seeders = Some(3);
    ix.seed_ratio = Some(2.5);
    ix.pack_seed_time = Some(120);
    ix.priority = 10;
    let p = plan(&sonarr(), &[ix], &[], &schema(), &[]);
    assert!(p.problems.is_empty(), "{:?}", p.problems);
    let [Op::Add { indexer: 3, entry }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(entry["name"], "ix3 (dredgr)");
    assert_eq!(
        (entry["id"].clone(), entry["tags"].clone(), entry["implementation"].clone(), entry["priority"].clone()),
        (json!(0), json!([]), json!("Torznab"), json!(10))
    );
    assert!(
        entry.get("infoLink").is_none() && entry.get("presets").is_none(),
        "the schema's own keys are not sent: {entry}"
    );
    assert_eq!(value(entry, "baseUrl"), json!("http://127.0.0.1:9696/3/"));
    assert_eq!(value(entry, "apiPath"), json!("/api"));
    assert_eq!(value(entry, "apiKey"), json!("key"));
    assert_eq!(value(entry, "categories"), json!([5000, 5040]), "within the sync categories, anime apart");
    assert_eq!(value(entry, "animeCategories"), json!([5070]));
    assert_eq!(value(entry, "minimumSeeders"), json!(3), "the indexer's over the profile's");
    assert_eq!(
        (
            value(entry, "seedCriteria.seedRatio"),
            value(entry, "seedCriteria.seedTime"),
            value(entry, "seedCriteria.seasonPackSeedTime")
        ),
        (json!(2.5), Value::Null, json!(120))
    );
    assert_eq!(value(entry, "multiLanguages"), Value::Null, "the app's own fields keep the schema's value");
    assert_eq!(entry["fields"][0]["label"], "baseUrl", "a field keeps the rest of the schema's field");
}

#[test]
fn usenet_and_radarr_entries_get_only_their_fields() {
    let mut nzb = indexer(6, &[2000, 2040, 5000]);
    nzb.protocol = Protocol::Usenet;
    let p = plan(&radarr(), &[nzb], &[], &schema(), &[]);
    let [Op::Add { entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(
        (entry["implementation"].clone(), entry["configContract"].clone()),
        (json!("Newznab"), json!("NewznabSettings"))
    );
    assert_eq!(value(entry, "categories"), json!([2000, 2040]));
    assert_eq!(value(entry, "animeCategories"), Value::Null, "Radarr has none: the schema's field left alone");
    assert!(field(entry, "minimumSeeders").is_none());

    let mut tv = indexer(7, &[2000]);
    tv.pack_seed_time = Some(5);
    let p = plan(&radarr(), &[tv], &[], &schema(), &[]);
    let [Op::Add { entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(value(entry, "seedCriteria.seasonPackSeedTime"), Value::Null, "season packs are Sonarr's");
    assert_eq!(value(entry, "minimumSeeders"), json!(1), "the profile's");
}

/// Lidarr's pack seed time is its discographies', Whisparr's its season packs'; Whisparr's
/// entries have no blocklist flag; neither has anime fields (recorded; the whole of it
/// against Prowlarr's writes: `xtask compare_syncmore::replay`).
#[test]
fn lidarr_and_whisparr_entries_get_their_fields() {
    let mut torznab = template("Torznab");
    torznab["fields"]
        .as_array_mut()
        .expect("fields")
        .push(json!({"name": "seedCriteria.discographySeedTime", "value": null}));
    let schema = vec![template("Newznab"), torznab];
    let mut ix = indexer(4, &[3000, 3040, 6000, 6040, 5070]);
    (ix.pack_seed_time, ix.seed_time) = (Some(90), Some(30));
    let reject = true;
    let lidarr = App {
        kind: AppKind::Lidarr,
        sync_categories: vec![3000, 3010, 3040],
        anime_categories: vec![5070],
        anime_standard_format_search: true,
        reject_blocklisted: reject,
        ..sonarr()
    };
    let whisparr = App {
        kind: AppKind::Whisparr,
        sync_categories: vec![6000, 6040],
        anime_categories: vec![5070],
        anime_standard_format_search: true,
        reject_blocklisted: reject,
        ..sonarr()
    };
    for (app, categories, discography, season, blocklist) in [
        (&lidarr, json!([3000, 3040]), json!(90), Value::Null, json!(true)),
        (&whisparr, json!([6000, 6040]), Value::Null, json!(90), Value::Null),
    ] {
        let p = plan(app, std::slice::from_ref(&ix), &[], &schema, &[]);
        let [Op::Add { entry, .. }] = p.ops.as_slice() else { panic!("{:?}: {:?}", app.kind, p.ops) };
        assert_eq!(value(entry, "categories"), categories, "{:?}", app.kind);
        assert_eq!(
            (value(entry, "seedCriteria.discographySeedTime"), value(entry, "seedCriteria.seasonPackSeedTime")),
            (discography, season),
            "{:?}",
            app.kind
        );
        assert_eq!(value(entry, "seedCriteria.seedTime"), json!(30));
        assert_eq!(value(entry, "rejectBlocklistedTorrentHashesWhileGrabbing"), blocklist, "{:?}", app.kind);
        assert_eq!(
            (value(entry, "animeCategories"), value(entry, "animeStandardFormatSearch")),
            (Value::Null, Value::Null),
            "{:?}: Sonarr's alone",
            app.kind
        );
    }
    assert!(
        plan(&lidarr, &[indexer(5, &[5070])], &[], &schema, &[]).ops.is_empty(),
        "an indexer with only anime categories not wanted"
    );
    assert_eq!(
        (AppKind::Lidarr.api(), AppKind::Whisparr.api(), AppKind::Sonarr.api()),
        ("/api/v1", "/api/v3", "/api/v3")
    );
}

#[test]
fn an_indexer_is_wanted_by_categories_tags_and_level() {
    let app = sonarr();
    let anime_only = indexer(1, &[5070]);
    let movies = indexer(2, &[2000, 2040]);
    let p = plan(&app, &[anime_only, movies.clone()], &[], &schema(), &[]);
    assert_eq!(p.ops.len(), 1, "anime categories alone are enough, movies are not: {:?}", p.ops);

    let tagged = App { tags: vec![4], ..sonarr() };
    let mut with = indexer(3, &[5000]);
    with.tags = vec![1, 4];
    let without = indexer(4, &[5000]);
    let p = plan(&tagged, &[with, without], &[], &schema(), &[]);
    assert!(matches!(p.ops.as_slice(), [Op::Add { indexer: 3, .. }]), "{:?}", p.ops);

    let off = App { level: Level::Disabled, ..sonarr() };
    let stale = listed(&sonarr(), &indexer(9, &[5000]), 1);
    assert_eq!(
        plan(&off, &[indexer(5, &[5000])], &[stale], &schema(), &[]),
        Plan::default(),
        "a disabled app is left alone"
    );
}

#[test]
fn a_disabled_indexer_is_not_added_but_kept_with_its_flags_off() {
    let mut ix = indexer(4, &[5000]);
    let held = listed(&sonarr(), &ix, 11);
    ix.enabled = false;
    assert!(plan(&sonarr(), std::slice::from_ref(&ix), &[], &schema(), &[]).ops.is_empty());
    let p = plan(&sonarr(), &[ix], std::slice::from_ref(&held), &schema(), &[]);
    let [Op::Update { indexer: 4, id: 11, entry }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    for flag in ["enableRss", "enableAutomaticSearch", "enableInteractiveSearch"] {
        assert_eq!(entry[flag], false, "{flag}");
    }
}

/// A disabled indexer whose categories dredgr cannot know without asking its site: its
/// entries keep their own categories and get every other value, searches off; it is never
/// added; a tag the app no longer shares still deletes it. An enabled one of unknown categories
/// is left alone, never deleted on a guess.
#[test]
fn an_indexer_of_unknown_categories_keeps_its_entries_categories() {
    let mut ix = indexer(4, &[5000, 5040]);
    let held = listed(&sonarr(), &ix, 11);
    (ix.enabled, ix.categories, ix.priority) = (false, None, 7);
    let p = plan(&sonarr(), std::slice::from_ref(&ix), std::slice::from_ref(&held), &schema(), &[]);
    let [Op::Update { indexer: 4, id: 11, entry }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    for flag in ["enableRss", "enableAutomaticSearch", "enableInteractiveSearch"] {
        assert_eq!(entry[flag], false, "{flag}");
    }
    assert_eq!(entry["priority"], 7);
    assert_eq!(
        (value(entry, "categories"), value(entry, "animeCategories")),
        (json!([5000, 5040]), json!([])),
        "the entry's own"
    );
    assert!(plan(&sonarr(), std::slice::from_ref(&ix), &[], &schema(), &[]).ops.is_empty(), "never added");
    let tagged = App { tags: vec![9], ..sonarr() };
    assert!(matches!(
        plan(&tagged, std::slice::from_ref(&ix), std::slice::from_ref(&held), &schema(), &[]).ops.as_slice(),
        [Op::Delete { indexer: 4, id: 11 }]
    ));

    ix.enabled = true;
    assert_eq!(
        plan(&sonarr(), std::slice::from_ref(&ix), &[held], &schema(), &[]),
        Plan::default(),
        "an enabled one is left alone"
    );
    assert!(plan(&sonarr(), &[ix], &[], &schema(), &[]).ops.is_empty(), "nor added");
}

#[test]
fn an_entry_in_line_is_left_alone() {
    let mut ix = indexer(3, &[5040, 5000]);
    ix.seed_ratio = Some(1.0);
    let mut held = listed(&sonarr(), &ix, 6);
    // As the app answers: categories in another order, 1.0 as 1, the key masked, its own
    // fields and keys added.
    for f in held["fields"].as_array_mut().expect("fields") {
        match f["name"].as_str() {
            Some("categories") => f["value"] = json!([5040, 5000]),
            Some("seedCriteria.seedRatio") => f["value"] = json!(1),
            _ => {}
        }
    }
    held["protocol"] = json!("torrent");
    held["supportsRss"] = json!(true);
    let p = plan(&sonarr(), &[ix], &[held], &schema(), &[]);
    assert_eq!(p, Plan::default());
}

#[test]
fn a_changed_entry_is_written_back_and_only_full_sync_does_it() {
    let mut ix = indexer(3, &[5000, 5040]);
    let mut held = listed(&sonarr(), &ix, 6);
    held["enableRss"] = json!(false);
    held["seasonSearchMaximumSingleEpisodeAge"] = json!(7);
    ix.priority = 5;
    let p = plan(&sonarr(), std::slice::from_ref(&ix), std::slice::from_ref(&held), &schema(), &[]);
    let [Op::Update { id: 6, entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!((entry["enableRss"].clone(), entry["priority"].clone()), (json!(true), json!(5)));
    assert_eq!(entry["seasonSearchMaximumSingleEpisodeAge"], 7, "the app's own values are kept");
    assert_eq!(value(entry, "apiKey"), json!("key"), "the key is sent, not the mask");

    let add_only = App { level: Level::AddOnly, ..sonarr() };
    assert!(plan(&add_only, &[ix], &[held], &schema(), &[]).ops.is_empty());
}

#[test]
fn only_names_dredgr_gave_follow_the_indexer() {
    let mut ix = indexer(3, &[5000]);
    let ours = listed(&sonarr(), &ix, 1);
    let mut adopted = listed(&sonarr(), &ix, 2);
    adopted["name"] = json!("synctv (Prowlarr)");
    let mut users = listed(&sonarr(), &ix, 3);
    users["name"] = json!("my tv");
    ix.name = "renamed".into();
    let p = plan(&sonarr(), &[ix], &[ours, adopted, users], &schema(), &[]);
    let [Op::Update { id: 1, entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(entry["name"], "renamed (dredgr)");
}

#[test]
fn ours_is_dredgrs_feed_url_or_a_known_entry_that_still_points_at_the_indexer() {
    let ix = indexer(3, &[5000]);
    let mut entries = Vec::new();
    for (id, url) in [
        (1, "http://127.0.0.1:9696/3"),
        (2, "HTTP://127.0.0.1:9696/3/"),
        (3, "http://127.0.0.1:9696/30/"),
        (4, "http://127.0.0.1:9697/3/"),
        (5, "http://old-name:9696/3/"),
        (6, "http://old-name:9696/4/"),
        (7, "http://127.0.0.1:9696/3/api"),
        (8, "http://127.0.0.1:9696/"),
    ] {
        let mut e = listed(&sonarr(), &ix, id);
        for f in e["fields"].as_array_mut().expect("fields") {
            if f["name"] == "baseUrl" {
                f["value"] = json!(url);
            }
        }
        entries.push(e);
    }
    let written_before_the_address_changed = [(5, 3), (6, 3)];
    let p = plan(&sonarr(), std::slice::from_ref(&ix), &entries, &schema(), &written_before_the_address_changed);
    let touched: Vec<(u64, &str)> = p
        .ops
        .iter()
        .map(|op| match op {
            Op::Update { id, .. } => (*id, "update"),
            Op::Delete { id, .. } => (*id, "delete"),
            Op::Add { .. } => (0, "add"),
        })
        .collect();
    assert_eq!(
        touched,
        [(1, "update"), (2, "update"), (3, "delete"), (5, "update")],
        "6 points at another indexer's path; 4, 7 and 8 are not ours"
    );
    let Op::Update { entry, .. } = &p.ops[3] else { unreachable!() };
    assert_eq!(value(entry, "baseUrl"), json!("http://127.0.0.1:9696/3/"));
}

#[test]
fn unwanted_entries_of_ours_are_deleted_also_in_add_only() {
    let held = [listed(&sonarr(), &indexer(3, &[5000]), 1), listed(&sonarr(), &indexer(4, &[5000]), 2)];
    let add_only = App { level: Level::AddOnly, sync_categories: vec![5040], ..sonarr() };
    let p = plan(&add_only, &[indexer(3, &[5000]), indexer(5, &[5040])], &held, &schema(), &[]);
    assert!(
        matches!(
            p.ops.as_slice(),
            [Op::Delete { indexer: 3, id: 1 }, Op::Delete { indexer: 4, id: 2 }, Op::Add { indexer: 5, .. }]
        ),
        "{:?}",
        p.ops
    );
}

#[test]
fn a_changed_protocol_replaces_the_entry() {
    let mut ix = indexer(3, &[5000]);
    let held = listed(&sonarr(), &ix, 1);
    ix.protocol = Protocol::Usenet;
    let p = plan(&sonarr(), &[ix], &[held], &schema(), &[]);
    assert!(
        matches!(p.ops.as_slice(), [Op::Delete { id: 1, .. }, Op::Add { indexer: 3, entry }] if entry["implementation"] == "Newznab"),
        "{:?}",
        p.ops
    );
}

#[test]
fn a_schema_without_the_kind_is_reported() {
    let p = plan(&sonarr(), &[indexer(3, &[5000])], &[], &[template("Newznab")], &[]);
    assert!(p.ops.is_empty());
    assert_eq!(p.problems, [(3, "Not written: the app's indexer schema has no Torznab entry.".to_string())]);
}

#[test]
fn caps_categories_are_the_mapped_standard_ones_with_their_parents() {
    use dredgr_engine::categories::{CategoryMap, Mapping};
    let m = |tracker: &str, standard: u32, custom: Option<u32>| Mapping {
        tracker: tracker.into(),
        standard,
        custom,
        desc: None,
        default: false,
    };
    let map = CategoryMap {
        mappings: vec![m("1", 5040, None), m("2", 2000, Some(100_002)), m("3", 5040, None), m("4", 3010, None)],
    };
    assert_eq!(caps_categories(&map), [2000, 3000, 3010, 5000, 5040]);
}

/// A Torrent RSS Feed lists every release in Other (8000) only: an app whose sync
/// categories lack 8000 (the apps' defaults) gets no entry for it, one that has it an entry with
/// 8000 alone, as Prowlarr syncs it.
#[test]
fn a_torrent_rss_feed_goes_only_to_apps_that_sync_other() {
    let feed = dredgr_native::Native::new("torrentrss", "http://feed.test/rss.php?passkey=k", &[]).expect("the feed");
    let mut ix = indexer(1, &[]);
    ix.categories = Some(caps_categories(&feed.caps().map));
    assert_eq!(ix.categories.as_deref(), Some(&[8000][..]));
    assert_eq!(plan(&sonarr(), std::slice::from_ref(&ix), &[], &schema(), &[]), Plan::default());
    assert_eq!(plan(&radarr(), std::slice::from_ref(&ix), &[], &schema(), &[]), Plan::default());
    let other = App { sync_categories: vec![5000, 5030, 5040, 8000], ..sonarr() };
    let p = plan(&other, &[ix], &[], &schema(), &[]);
    let [Op::Add { entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!((value(entry, "categories"), value(entry, "animeCategories")), (json!([8000]), json!([])));
}

/// Where an indexer goes (`/sync/targets`): exactly the apps a sync adds or keeps a
/// searching entry for it in, by the same rules (Prowlarr's recorded steps replayed against it:
/// `xtask compare_sync`).
#[test]
fn an_indexer_goes_where_a_sync_adds_it() {
    let tv = indexer(1, &[5000]);
    let (tagged, untagged) = (App { tags: vec![4], ..sonarr() }, App { tags: vec![], ..sonarr() });
    let mut with = tv.clone();
    with.tags = vec![4];
    let off = Indexer { enabled: false, ..tv.clone() };
    let unknown = Indexer { categories: None, ..tv.clone() };
    for (app, ix, want) in [
        (&sonarr(), &tv, true),
        (&radarr(), &tv, false),
        (&tagged, &tv, false),
        (&tagged, &with, true),
        (&untagged, &with, true),
        (&App { level: Level::AddOnly, ..sonarr() }, &tv, true),
        (&App { level: Level::Disabled, ..sonarr() }, &tv, false),
        (&sonarr(), &off, false),
        (&sonarr(), &unknown, false),
    ] {
        assert_eq!(
            app.sends(ix),
            want,
            "{:?} {:?} tags {:?} to {:?} level {:?}",
            ix.enabled,
            ix.categories,
            ix.tags,
            app.tags,
            app.level
        );
        let added =
            plan(app, std::slice::from_ref(ix), &[], &schema(), &[]).ops.iter().any(|o| matches!(o, Op::Add { .. }));
        assert_eq!(added, want, "the planner adds it where it is sent");
    }
}

/// Sonarr 5's schema (5.0.0.3041, `SeedCriteriaSettings`): Sonarr 4's with the season-pack seed
/// goal (default 0, standard goals) and ratio before the season-pack seed time.
fn sonarr5_schema() -> Vec<Value> {
    let mut torznab = template("Torznab");
    let fields = torznab["fields"].as_array_mut().expect("fields");
    let at = fields.iter().position(|f| f["name"] == "seedCriteria.seasonPackSeedTime").expect("pack seed time");
    fields.insert(
        at,
        json!({"name": "seedCriteria.seasonPackSeedRatio", "label": "Season-Pack Seed Ratio", "value": null}),
    );
    fields.insert(at, json!({"name": "seedCriteria.seasonPackSeedGoal", "label": "Season-Pack Seed Goal", "value": 0}));
    vec![template("Newznab"), torznab]
}

fn added(p: &Plan) -> &Value {
    let [Op::Add { entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    entry
}

#[test]
fn sonarr5_gets_the_season_pack_goal_only_with_a_pack_seed_time() {
    let mut ix = indexer(3, &[5000]);
    ix.seed_ratio = Some(2.5);
    ix.pack_seed_time = Some(120);
    let p = plan(&sonarr(), std::slice::from_ref(&ix), &[], &sonarr5_schema(), &[]);
    let entry = added(&p);
    assert_eq!(
        (
            value(entry, "seedCriteria.seasonPackSeedGoal"),
            value(entry, "seedCriteria.seasonPackSeedRatio"),
            value(entry, "seedCriteria.seasonPackSeedTime")
        ),
        (json!(1), json!(2.5), json!(120))
    );

    ix.pack_seed_time = None;
    let p = plan(&sonarr(), &[ix], &[], &sonarr5_schema(), &[]);
    let entry = added(&p);
    assert_eq!(
        (value(entry, "seedCriteria.seasonPackSeedGoal"), value(entry, "seedCriteria.seasonPackSeedRatio")),
        (json!(0), Value::Null),
        "the app's own default"
    );
}

#[test]
fn sonarr4_entries_get_no_season_pack_goal() {
    let mut ix = indexer(3, &[5000]);
    ix.seed_ratio = Some(2.5);
    ix.pack_seed_time = Some(120);
    let p = plan(&sonarr(), &[ix], &[], &schema(), &[]);
    let names = |entry: &Value| -> Vec<Value> {
        entry["fields"].as_array().expect("fields").iter().map(|f| f["name"].clone()).collect()
    };
    assert_eq!(names(added(&p)), names(&template("Torznab")), "Sonarr 4's entry keeps its schema's fields");
}

#[test]
fn a_later_sync_keeps_the_season_pack_goal_the_user_set() {
    let mut ix = indexer(3, &[5000]);
    ix.seed_ratio = Some(2.5);
    ix.pack_seed_time = Some(120);
    let p = plan(&sonarr(), std::slice::from_ref(&ix), &[], &sonarr5_schema(), &[]);
    let mut held = added(&p).clone();
    held["id"] = json!(6);
    for f in held["fields"].as_array_mut().expect("fields") {
        if f["name"] == "seedCriteria.seasonPackSeedGoal" {
            f["value"] = json!(0);
        }
    }
    assert_eq!(
        plan(&sonarr(), std::slice::from_ref(&ix), std::slice::from_ref(&held), &sonarr5_schema(), &[]),
        Plan::default(),
        "the user's goal 0 stays"
    );

    ix.seed_ratio = Some(3.0);
    let p = plan(&sonarr(), std::slice::from_ref(&ix), std::slice::from_ref(&held), &sonarr5_schema(), &[]);
    let [Op::Update { id: 6, entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(
        (value(entry, "seedCriteria.seasonPackSeedGoal"), value(entry, "seedCriteria.seasonPackSeedRatio")),
        (json!(0), json!(3.0)),
        "the ratio follows, the goal stays"
    );

    ix.pack_seed_time = Some(240);
    let p = plan(&sonarr(), std::slice::from_ref(&ix), std::slice::from_ref(&held), &sonarr5_schema(), &[]);
    let [Op::Update { id: 6, entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(
        (value(entry, "seedCriteria.seasonPackSeedGoal"), value(entry, "seedCriteria.seasonPackSeedTime")),
        (json!(1), json!(240)),
        "a pack seed time changed in dredgr is applied"
    );

    ix.pack_seed_time = None;
    let p = plan(&sonarr(), &[ix], &[held], &sonarr5_schema(), &[]);
    let [Op::Update { id: 6, entry, .. }] = p.ops.as_slice() else { panic!("{:?}", p.ops) };
    assert_eq!(
        (value(entry, "seedCriteria.seasonPackSeedGoal"), value(entry, "seedCriteria.seasonPackSeedRatio")),
        (json!(0), json!(2.5)),
        "without a pack seed time both stay as the app has them"
    );
}
