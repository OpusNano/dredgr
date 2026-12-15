//! App sync's planner: what dredgr must write into one app (Sonarr,
//! Radarr, Lidarr, Whisparr, Readarr, Mylar, LazyLibrarian) so that the app holds an indexer entry for each indexer it should,
//! set as it should, and none it should not. Pure: it reads the app's entries as the app's API
//! lists them (`GET {api}/indexer`, [`Row::api`]) and the app's indexer schema
//! (`GET {api}/indexer/schema`), Mylar's and LazyLibrarian's providers as [`mylar`] and [`lazylibrarian`] turn them into entries, and gives the requests to send; sending them, retrying and
//! recording what was created is the caller's.
//!
//! The rules are those Prowlarr's sync follows (observed, `verify/golden/<prowlarr>/sync/`),
//! but for three deliberate differences (`verify/EXPLAINED.toml`): entries dredgr creates are
//! named `{Name} (dredgr)` and only names ending that way follow the indexer's (adopted
//! entries, and names a user gave in the app, are kept); every sync is a full comparison of the
//! app's list against the wanted set, so a change (an app's tags, too) applies at once rather
//! than at the next scheduled sync; and the list is read once, not each entry again.

use crate::openapi::api_enum;
use serde_json::{Map, Value, json};

pub const SUFFIX: &str = " (dredgr)";

const MASKED: &str = "********";

const SEASON_PACK_GOAL: &str = "seedCriteria.seasonPackSeedGoal";
const SEASON_PACK_RATIO: &str = "seedCriteria.seasonPackSeedRatio";

api_enum! {
    /// Which app it is.
    pub enum AppKind {
        Sonarr = "sonarr",
        Radarr = "radarr",
        Lidarr = "lidarr",
        Whisparr = "whisparr",
        Readarr = "readarr",
        Mylar = "mylar",
        LazyLibrarian = "lazylibrarian",
    }
}

/// Prowlarr's sync levels: `disabled`, `addOnly` ("add and remove only"), `fullSync`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Disabled,
    AddOnly,
    Full,
}

#[derive(Clone, Debug)]
pub struct App {
    pub kind: AppKind,
    pub level: Level,
    pub dredgr_url: String,
    pub api_key: String,
    pub sync_categories: Vec<u32>,
    pub anime_categories: Vec<u32>,
    pub anime_standard_format_search: bool,
    pub reject_blocklisted: bool,
    pub tags: Vec<u64>,
}

/// What differs between the apps, one row per [`AppKind`] in its order.
pub struct Row {
    pub name: &'static str,
    /// The API's root path.
    pub api: &'static str,
    /// Where the app listens unless told otherwise.
    pub url: &'static str,
    /// The categories the app syncs and (Sonarr) syncs as anime: the defaults of Prowlarr's app
    /// schema (recorded, `app_schema` in `verify/golden/<prowlarr>/sync/sync.json` and
    /// `syncmore.json`).
    pub sync: &'static [u32],
    pub anime: &'static [u32],
    /// The entry field an indexer's pack seed time goes to (minutes): Sonarr's and Whisparr's
    /// season packs, Lidarr's and Readarr's discographies; Radarr has none (recorded).
    pub pack_seed_field: Option<&'static str>,
    pub blocklist_flag: bool,
    /// The versions synced, as text for a refusal.
    pub synced: &'static str,
    /// The oldest version synced, by major version: the row of the version's own major, else the
    /// last. Empty: any version (Prowlarr reads none of Whisparr's or Readarr's).
    pub oldest: &'static [[u32; 3]],
}

const ROWS: [Row; 7] = [
    Row {
        name: "Sonarr",
        api: "/api/v3",
        url: "http://localhost:8989",
        sync: &[5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090],
        anime: &[5070],
        pack_seed_field: Some("seedCriteria.seasonPackSeedTime"),
        blocklist_flag: true,
        synced: "3.0.5 and later",
        oldest: &[[3, 0, 5]],
    },
    Row {
        name: "Radarr",
        api: "/api/v3",
        url: "http://localhost:7878",
        sync: &[2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060, 2070, 2080, 2090],
        anime: &[],
        pack_seed_field: None,
        blocklist_flag: true,
        synced: "3.1.1 to 3.x and 4.0.4 and later",
        oldest: &[[3, 1, 1], [4, 0, 4]],
    },
    Row {
        name: "Lidarr",
        api: "/api/v1",
        url: "http://localhost:8686",
        sync: &[3000, 3010, 3030, 3040, 3050, 3060],
        anime: &[],
        pack_seed_field: Some("seedCriteria.discographySeedTime"),
        blocklist_flag: true,
        synced: "1.0.2 and later",
        oldest: &[[1, 0, 2]],
    },
    Row {
        name: "Whisparr",
        api: "/api/v3",
        url: "http://localhost:6969",
        sync: &[6000, 6010, 6020, 6030, 6040, 6045, 6050, 6070, 6080, 6090],
        anime: &[],
        pack_seed_field: Some("seedCriteria.seasonPackSeedTime"),
        blocklist_flag: false,
        synced: "any version",
        oldest: &[],
    },
    Row {
        name: "Readarr",
        api: "/api/v1",
        url: "http://localhost:8787",
        sync: &[3030, 7000, 7010, 7020, 7030, 7040, 7050, 7060],
        anime: &[],
        pack_seed_field: Some("seedCriteria.discographySeedTime"),
        blocklist_flag: true,
        synced: "any version",
        oldest: &[],
    },
    Row {
        name: "Mylar",
        api: "/api",
        url: "http://localhost:8090",
        sync: &[7030],
        anime: &[],
        pack_seed_field: None,
        blocklist_flag: false,
        synced: mylar::SYNCED,
        oldest: &[],
    },
    Row {
        name: "LazyLibrarian",
        api: "/api",
        url: "http://localhost:5299",
        sync: &[3030, 7000, 7010, 7020, 7030, 7040, 7050, 7060],
        anime: &[],
        pack_seed_field: None,
        blocklist_flag: false,
        synced: lazylibrarian::SYNCED,
        oldest: &[],
    },
];

impl AppKind {
    pub const ALL: [AppKind; 7] = [
        AppKind::Sonarr,
        AppKind::Radarr,
        AppKind::Lidarr,
        AppKind::Whisparr,
        AppKind::Readarr,
        AppKind::Mylar,
        AppKind::LazyLibrarian,
    ];

    /// Whether the app is written through its provider commands (`GET /api?cmd=…`), not an
    /// indexer API.
    pub fn commands(self) -> bool {
        matches!(self, AppKind::Mylar | AppKind::LazyLibrarian)
    }

    pub fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Disabled, Level::AddOnly, Level::Full];

    pub fn word(self) -> &'static str {
        match self {
            Level::Disabled => "disabled",
            Level::AddOnly => "addOnly",
            Level::Full => "fullSync",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub rss: bool,
    pub automatic: bool,
    pub interactive: bool,
    pub minimum_seeders: u32,
}

impl Default for Profile {
    fn default() -> Profile {
        Profile { rss: true, automatic: true, interactive: true, minimum_seeders: 1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Torrent,
    Usenet,
}

#[derive(Clone, Debug)]
pub struct Indexer {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub protocol: Protocol,
    pub priority: i64,
    pub categories: Option<Vec<u32>>,
    pub tags: Vec<u64>,
    pub profile: Profile,
    pub minimum_seeders: Option<u32>,
    pub seed_ratio: Option<f64>,
    pub seed_time: Option<u32>,
    pub pack_seed_time: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Add { indexer: u64, entry: Value },
    Update { indexer: u64, id: u64, entry: Value },
    Delete { indexer: u64, id: u64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub problems: Vec<(u64, String)>,
}

pub fn caps_categories(map: &dredgr_engine::categories::CategoryMap) -> Vec<u32> {
    let mut out: Vec<u32> =
        map.mappings.iter().flat_map(|m| [m.standard, dredgr_engine::categories::parent(m.standard)]).collect();
    out.sort_unstable();
    out.dedup();
    out
}

struct Wanted<'a> {
    indexer: &'a Indexer,
    name: String,
    implementation: &'static str,
    top: Vec<(&'static str, Value)>,
    fields: Vec<(&'static str, Value)>,
    with_pack: Vec<(&'static str, Value)>,
    pack_field: Option<&'static str>,
}

impl App {
    /// The values this app's entry for `ix` should hold, or `None` when the app should not hold
    /// one.
    fn wanted<'a>(&self, ix: &'a Indexer) -> Option<Wanted<'a>> {
        if !self.tags.is_empty() && !self.tags.iter().any(|t| ix.tags.contains(t)) {
            return None;
        }
        let mylar = self.kind == AppKind::Mylar;
        let lazylibrarian = self.kind == AppKind::LazyLibrarian;
        let mut with_pack = Vec::new();
        let base = format!("{}/{}/", self.dredgr_url, ix.id);
        let mut fields = vec![
            ("baseUrl", json!(if self.kind.commands() { base + "api" } else { base })),
            ("apiPath", json!("/api")),
            ("apiKey", json!(self.api_key)),
        ];
        if let Some(known) = &ix.categories {
            let within = |of: &[u32]| -> Vec<u32> {
                let mut c: Vec<u32> = known.iter().copied().filter(|c| of.contains(c)).collect();
                c.sort_unstable();
                c.dedup();
                c
            };
            let categories = within(&self.sync_categories);
            let anime = if self.kind == AppKind::Sonarr { within(&self.anime_categories) } else { Vec::new() };
            if categories.is_empty() && anime.is_empty() {
                return None;
            }
            fields.push(("categories", json!(categories)));
            if self.kind == AppKind::Sonarr {
                fields.push(("animeCategories", json!(anime)));
            }
        } else if ix.enabled {
            return None;
        }
        let p = &ix.profile;
        let on = ix.enabled;
        let (implementation, contract) = match ix.protocol {
            Protocol::Torrent => ("Torznab", "TorznabSettings"),
            Protocol::Usenet => ("Newznab", "NewznabSettings"),
        };
        let top = if self.kind.commands() {
            vec![("enabled", json!(on && (p.rss || p.automatic || p.interactive)))]
        } else {
            vec![
                ("enableRss", json!(on && p.rss)),
                ("enableAutomaticSearch", json!(on && p.automatic)),
                ("enableInteractiveSearch", json!(on && p.interactive)),
                ("priority", json!(ix.priority)),
                ("configContract", json!(contract)),
            ]
        };
        let mut name = format!("{}{SUFFIX}", ix.name);
        if mylar {
            name = mylar::listable(&name);
        }
        if self.kind == AppKind::Sonarr {
            fields.push(("animeStandardFormatSearch", json!(self.anime_standard_format_search)));
        }
        if lazylibrarian {
            // Prowlarr's (recorded): LazyLibrarian searches the highest `dlpriority` first.
            fields.push(("dlpriority", json!(51 - ix.priority)));
            if ix.protocol == Protocol::Torrent {
                fields.push(("seeders", json!(ix.minimum_seeders.unwrap_or(p.minimum_seeders))));
                fields.push(("seed_ratio", json!(ix.seed_ratio.unwrap_or_default())));
                fields.push(("seed_duration", json!(ix.seed_time.unwrap_or_default())));
            }
        }
        if ix.protocol == Protocol::Torrent {
            fields.push(("minimumSeeders", json!(ix.minimum_seeders.unwrap_or(p.minimum_seeders))));
            fields.push(("seedCriteria.seedRatio", json!(ix.seed_ratio)));
            fields.push(("seedCriteria.seedTime", json!(ix.seed_time)));
            if let Some(pack) = self.kind.row().pack_seed_field {
                fields.push((pack, json!(ix.pack_seed_time)));
            }
            // Sonarr 5 (`SeedConfigProvider`) applies the season-pack seed time and ratio
            // only when the season-pack seed goal is 1, and an entry added after its
            // migration 220 takes the goal 0: a pack seed time would be silently ignored.
            // Sonarr 4's entries have neither field, so they skip both.
            if self.kind == AppKind::Sonarr && ix.pack_seed_time.is_some() {
                fields.push((SEASON_PACK_RATIO, json!(ix.seed_ratio)));
                with_pack.push((SEASON_PACK_GOAL, json!(1)));
            }
            if self.kind.row().blocklist_flag {
                fields.push(("rejectBlocklistedTorrentHashesWhileGrabbing", json!(self.reject_blocklisted)));
            }
        }
        Some(Wanted {
            indexer: ix,
            name,
            implementation,
            top,
            fields,
            with_pack,
            pack_field: self.kind.row().pack_seed_field,
        })
    }

    pub fn sends(&self, ix: &Indexer) -> bool {
        self.level != Level::Disabled && ix.enabled && self.wanted(ix).is_some()
    }

    fn ours(&self, entry: &Value, known: &[(u64, u64)]) -> Option<u64> {
        let url = field(entry, "baseUrl")?.as_str()?;
        let mut trimmed = url.trim_end_matches('/');
        if self.kind.commands() {
            trimmed = trimmed.strip_suffix("/api").unwrap_or(trimmed);
        }
        let (base, id) = trimmed.rsplit_once('/')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = u64::from(id.parse::<u32>().ok()?);
        if base.eq_ignore_ascii_case(self.dredgr_url.trim_end_matches('/')) {
            return Some(id);
        }
        let entry_id = entry.get("id").and_then(Value::as_u64)?;
        known.contains(&(entry_id, id)).then_some(id)
    }
}

pub fn plan(app: &App, indexers: &[Indexer], actual: &[Value], schema: &[Value], known: &[(u64, u64)]) -> Plan {
    plan_keyed(app, indexers, actual, schema, known, &[])
}

pub fn plan_keyed(
    app: &App,
    indexers: &[Indexer],
    actual: &[Value],
    schema: &[Value],
    known: &[(u64, u64)],
    stale: &[u64],
) -> Plan {
    let mut plan = Plan::default();
    if app.level == Level::Disabled {
        return plan;
    }
    let wanted: Vec<Wanted<'_>> = indexers.iter().filter_map(|ix| app.wanted(ix)).collect();
    let mut held: Vec<u64> = Vec::new();
    for entry in actual {
        let Some(ix) = app.ours(entry, known) else { continue };
        let Some(id) = entry.get("id").and_then(Value::as_u64) else { continue };
        held.push(ix);
        let Some(w) = wanted.iter().find(|w| w.indexer.id == ix) else {
            let wanted_unknown = indexers.iter().any(|i| i.id == ix && i.enabled && i.categories.is_none());
            if wanted_unknown {
                continue;
            }
            plan.ops.push(Op::Delete { indexer: ix, id });
            continue;
        };
        let stale = stale.contains(&id);
        if app.level != Level::Full {
            if stale {
                let mut keyed = entry.clone();
                if let Some(Value::Array(fields)) = keyed.get_mut("fields")
                    && let Some(f) = fields
                        .iter_mut()
                        .find(|f| f.get("name").and_then(Value::as_str) == Some("apiKey"))
                        .and_then(Value::as_object_mut)
                {
                    f.insert("value".into(), json!(app.api_key));
                    plan.ops.push(Op::Update { indexer: ix, id, entry: keyed });
                }
            }
            continue;
        }
        if entry.get("implementation").and_then(Value::as_str) != Some(w.implementation) {
            // Torznab became Newznab or back: the app keeps an entry's kind, so a new entry.
            plan.ops.push(Op::Delete { indexer: ix, id });
            held.pop();
            continue;
        }
        let mut updated = entry.clone();
        if write(&mut updated, w, None, stale) {
            plan.ops.push(Op::Update { indexer: ix, id, entry: updated });
        }
    }
    for w in &wanted {
        if held.contains(&w.indexer.id) || !w.indexer.enabled || w.indexer.categories.is_none() {
            continue;
        }
        let Some(template) =
            schema.iter().find(|s| s.get("implementation").and_then(Value::as_str) == Some(w.implementation))
        else {
            plan.problems.push((
                w.indexer.id,
                format!("Not written: the app's indexer schema has no {} entry.", w.implementation),
            ));
            continue;
        };
        let mut entry = template.clone();
        if let Some(o) = entry.as_object_mut() {
            o.insert("id".into(), json!(0));
            o.insert("tags".into(), json!([]));
            o.insert("implementation".into(), json!(w.implementation));
            for k in ["infoLink", "presets", "message"] {
                o.remove(k);
            }
        }
        write(&mut entry, w, Some(w.name.clone()), false);
        plan.ops.push(Op::Add { indexer: w.indexer.id, entry });
    }
    plan
}

/// The name of the entry the app test sends, before [`SUFFIX`] (as Prowlarr's "Test (Prowlarr)").
pub const TEST_NAME: &str = "Test";

/// The entry the app test asks the app to test (`POST {api}/indexer/test`), as Prowlarr's
/// (recorded): a Newznab entry from the app's schema at dredgr's indexer 0, which
/// answers the test feed (`api::test_answer`), with every category the app syncs and its three
/// search flags off. None when the app's schema has no Newznab entry.
pub fn test_entry(app: &App, schema: &[Value]) -> Option<Value> {
    let mut categories = app.sync_categories.clone();
    categories.extend(&app.anime_categories);
    let probe = Indexer {
        id: 0,
        name: TEST_NAME.into(),
        enabled: false,
        protocol: Protocol::Usenet,
        priority: 25,
        categories: Some(categories),
        tags: app.tags.clone(),
        profile: Profile::default(),
        minimum_seeders: None,
        seed_ratio: None,
        seed_time: None,
        pack_seed_time: None,
    };
    let at_any_level = App { level: Level::Full, ..app.clone() };
    let w = at_any_level.wanted(&probe)?;
    let mut entry =
        schema.iter().find(|s| s.get("implementation").and_then(Value::as_str) == Some(w.implementation))?.clone();
    if let Some(o) = entry.as_object_mut() {
        o.insert("id".into(), json!(0));
        o.insert("tags".into(), json!([]));
        for k in ["infoLink", "presets", "message"] {
            o.remove(k);
        }
    }
    write(&mut entry, &w, Some(w.name.clone()), false);
    Some(entry)
}

fn write(entry: &mut Value, w: &Wanted<'_>, name: Option<String>, stale_key: bool) -> bool {
    let Some(o) = entry.as_object_mut() else { return false };
    let mut changed = false;
    let new = name.is_some();
    let name =
        name.or_else(|| o.get("name").and_then(Value::as_str).filter(|n| n.ends_with(SUFFIX)).map(|_| w.name.clone()));
    if let Some(name) = name {
        changed |= set(o, "name", json!(name));
    }
    for (k, v) in &w.top {
        changed |= set(o, k, v.clone());
    }
    if let Some(Value::Array(fields)) = o.get_mut("fields") {
        let mut pack_changed = new;
        for (k, v) in &w.fields {
            let Some(f) = field_mut(fields, k) else { continue };
            let current = f.get("value").cloned().unwrap_or(Value::Null);
            // The app never shows the key: a masked one is taken as dredgr's (a changed key is
            // the caller's to push).
            let masked = *k == "apiKey" && current.as_str() == Some(MASKED) && !stale_key;
            if !masked && !same(&current, v) {
                changed = true;
                pack_changed |= w.pack_field == Some(*k);
            }
            f.insert("value".into(), v.clone());
        }
        if pack_changed {
            for (k, v) in &w.with_pack {
                let Some(f) = field_mut(fields, k) else { continue };
                changed |= !f.get("value").is_some_and(|c| same(c, v));
                f.insert("value".into(), v.clone());
            }
        }
    }
    changed
}

fn set(o: &mut Map<String, Value>, k: &str, v: Value) -> bool {
    let differs = !o.get(k).is_some_and(|c| same(c, &v));
    o.insert(k.to_string(), v);
    differs
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) if x.iter().chain(y).all(Value::is_number) => {
            let sorted = |v: &[Value]| {
                let mut n: Vec<f64> = v.iter().filter_map(Value::as_f64).collect();
                n.sort_by(f64::total_cmp);
                n.dedup();
                n
            };
            sorted(x) == sorted(y)
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b)),
        _ => a == b,
    }
}

fn field_mut<'a>(fields: &'a mut [Value], name: &str) -> Option<&'a mut Map<String, Value>> {
    fields.iter_mut().find(|f| f.get("name").and_then(Value::as_str) == Some(name)).and_then(Value::as_object_mut)
}

pub fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    entry.get("fields")?.as_array()?.iter().find(|f| f.get("name").and_then(Value::as_str) == Some(name))?.get("value")
}

pub mod lazylibrarian;
pub mod mylar;
pub mod run;
pub mod status;

#[cfg(test)]
mod tests;
