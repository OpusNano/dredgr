//! App sync's planner: what dredgr must write into one app (Sonarr,
//! Radarr, Lidarr, Whisparr) so that the app holds an indexer entry for each indexer it should,
//! set as it should, and none it should not. Pure: it reads the app's entries as the app's API
//! lists them (`GET {api}/indexer`, [`AppKind::api`]) and the app's indexer schema
//! (`GET {api}/indexer/schema`), and gives the requests to send; sending them, retrying and
//! recording what was created is the caller's.
//!
//! The rules are those Prowlarr's sync follows (observed, `verify/golden/<prowlarr>/sync/`),
//! but for three deliberate differences (`verify/EXPLAINED.toml`): entries dredgr creates are
//! named `{Name} (dredgr)` and only names ending that way follow the indexer's (adopted
//! entries, and names a user gave in the app, are kept); every sync is a full comparison of the
//! app's list against the wanted set, so a change (an app's tags, too) applies at once rather
//! than at the next scheduled sync; and the list is read once, not each entry again.
//!
//! - **Ours**: an entry whose `baseUrl` is `{dredgr_url}/{id}/` (the trailing `/` optional, the
//!   address compared without letter case), or one the caller knows dredgr wrote (`known`) whose
//!   URL still ends in `/{id}/` (the app's dredgr URL changed since). Everything else in the app
//!   is never touched.
//! - **Wanted**: the app is not disabled; the app has no tags or shares one with the indexer; the
//!   indexer's caps share a category with the app's sync categories (Sonarr: or its anime ones).
//! - **Added** (wanted, none of ours, the indexer enabled): the app's schema entry for Torznab or
//!   Newznab with dredgr's values; a disabled indexer is not added, but one already in the app is
//!   kept with its three search flags off.
//! - **Updated** (full sync only): an entry of ours whose values differ from the wanted ones; only
//!   the values dredgr owns are compared and written, the rest of the entry is the app's.
//! - **Deleted** (full sync and add-only): an entry of ours that is not wanted (the indexer gone,
//!   its categories or tags no longer matching).

use serde_json::{Map, Value, json};

/// The suffix of the names dredgr gives the entries it creates.
pub const SUFFIX: &str = " (dredgr)";

/// What the API key looks like in the apps' answers (they never show it).
const MASKED: &str = "********";

const SEASON_PACK_GOAL: &str = "seedCriteria.seasonPackSeedGoal";
const SEASON_PACK_RATIO: &str = "seedCriteria.seasonPackSeedRatio";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Sonarr,
    Radarr,
    Lidarr,
    Whisparr,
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
    /// dredgr's address as the app reaches it, without a trailing `/`.
    pub dredgr_url: String,
    /// The API key the app sends dredgr.
    pub api_key: String,
    pub sync_categories: Vec<u32>,
    /// Sonarr's anime categories (empty for the others).
    pub anime_categories: Vec<u32>,
    /// Sonarr's "anime standard format search".
    pub anime_standard_format_search: bool,
    /// "Reject blocklisted torrent hashes while grabbing" (torrent entries; Whisparr's have
    /// no such field).
    pub reject_blocklisted: bool,
    pub tags: Vec<u64>,
}

impl AppKind {
    pub const ALL: [AppKind; 4] = [AppKind::Sonarr, AppKind::Radarr, AppKind::Lidarr, AppKind::Whisparr];

    /// The word the store and the API use.
    pub fn word(self) -> &'static str {
        match self {
            AppKind::Sonarr => "sonarr",
            AppKind::Radarr => "radarr",
            AppKind::Lidarr => "lidarr",
            AppKind::Whisparr => "whisparr",
        }
    }

    /// The app's own name for itself (and Prowlarr's implementation name of it).
    pub fn name(self) -> &'static str {
        match self {
            AppKind::Sonarr => "Sonarr",
            AppKind::Radarr => "Radarr",
            AppKind::Lidarr => "Lidarr",
            AppKind::Whisparr => "Whisparr",
        }
    }

    /// The root of the app's API: Lidarr's is v1, the others' v3 (recorded).
    pub fn api(self) -> &'static str {
        match self {
            AppKind::Lidarr => "/api/v1",
            AppKind::Sonarr | AppKind::Radarr | AppKind::Whisparr => "/api/v3",
        }
    }

    /// Where the app listens unless told otherwise, and the categories it syncs and (Sonarr)
    /// syncs as anime: the defaults of Prowlarr's app schema (recorded, `app_schema` in
    /// `verify/golden/<prowlarr>/sync/sync.json` and `syncmore.json`).
    pub fn defaults(self) -> (&'static str, &'static [u32], &'static [u32]) {
        match self {
            AppKind::Sonarr => ("http://localhost:8989", &[5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090], &[5070]),
            AppKind::Radarr => {
                ("http://localhost:7878", &[2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060, 2070, 2080, 2090], &[])
            }
            AppKind::Lidarr => ("http://localhost:8686", &[3000, 3010, 3030, 3040, 3050, 3060], &[]),
            AppKind::Whisparr => {
                ("http://localhost:6969", &[6000, 6010, 6020, 6030, 6040, 6045, 6050, 6070, 6080, 6090], &[])
            }
        }
    }

    /// The entry field an indexer's pack seed time goes to (minutes): Sonarr's and Whisparr's
    /// season packs, Lidarr's discographies; Radarr has none (recorded).
    fn pack_seed_field(self) -> Option<&'static str> {
        match self {
            AppKind::Sonarr | AppKind::Whisparr => Some("seedCriteria.seasonPackSeedTime"),
            AppKind::Lidarr => Some("seedCriteria.discographySeedTime"),
            AppKind::Radarr => None,
        }
    }

    /// Whether the app's torrent entries have "reject blocklisted torrent hashes while
    /// grabbing" (Whisparr v2's do not).
    fn has_blocklist_flag(self) -> bool {
        self != AppKind::Whisparr
    }
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Disabled, Level::AddOnly, Level::Full];

    /// Prowlarr's word, which the store and the API use.
    pub fn word(self) -> &'static str {
        match self {
            Level::Disabled => "disabled",
            Level::AddOnly => "addOnly",
            Level::Full => "fullSync",
        }
    }
}

/// A sync profile (Prowlarr's "app profile").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub rss: bool,
    pub automatic: bool,
    pub interactive: bool,
    pub minimum_seeders: u32,
}

impl Default for Profile {
    /// Prowlarr's "Standard" profile.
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
    /// The standard categories of the indexer's caps (see [`caps_categories`]); None when they
    /// cannot be known without asking the site, which a disabled indexer's are not: its
    /// entries are then kept with their own categories, the rest written (its searches off),
    /// and it is never added.
    pub categories: Option<Vec<u32>>,
    pub tags: Vec<u64>,
    pub profile: Profile,
    /// The indexer's own minimum seeders, over the profile's.
    pub minimum_seeders: Option<u32>,
    pub seed_ratio: Option<f64>,
    /// Minutes.
    pub seed_time: Option<u32>,
    /// Minutes (Sonarr's and Whisparr's season packs, Lidarr's discographies).
    pub pack_seed_time: Option<u32>,
}

/// One request to send the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `POST {api}/indexer` with this entry.
    Add { indexer: u64, entry: Value },
    /// `PUT {api}/indexer/{id}` with the app's entry, dredgr's values written in.
    Update { indexer: u64, id: u64, entry: Value },
    /// `DELETE {api}/indexer/{id}`.
    Delete { indexer: u64, id: u64 },
}

/// What a sync must do, and what it could not plan: each problem by the indexer it concerns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub problems: Vec<(u64, String)>,
}

/// The standard categories of a caps category map, as its caps document lists them: each mapped
/// standard category and its parent, sorted, once.
pub fn caps_categories(map: &dredgr_engine::categories::CategoryMap) -> Vec<u32> {
    let mut out: Vec<u32> =
        map.mappings.iter().flat_map(|m| [m.standard, dredgr_engine::categories::parent(m.standard)]).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The values dredgr owns in one entry.
struct Wanted<'a> {
    indexer: &'a Indexer,
    implementation: &'static str,
    /// Top-level values, name apart.
    top: [(&'static str, Value); 5],
    /// Field values by field name; a field the app's entry does not have is skipped.
    fields: Vec<(&'static str, Value)>,
    /// Field values written only into a new entry or along with a change of the pack seed time
    /// field (`pack_field`), so that a later sync keeps what the user set in the app.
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
        let mut with_pack = Vec::new();
        let mut fields = vec![
            ("baseUrl", json!(format!("{}/{}/", self.dredgr_url, ix.id))),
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
            let anime = match self.kind {
                AppKind::Sonarr => within(&self.anime_categories),
                AppKind::Radarr | AppKind::Lidarr | AppKind::Whisparr => Vec::new(),
            };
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
        let top = [
            ("enableRss", json!(on && p.rss)),
            ("enableAutomaticSearch", json!(on && p.automatic)),
            ("enableInteractiveSearch", json!(on && p.interactive)),
            ("priority", json!(ix.priority)),
            ("configContract", json!(contract)),
        ];
        if self.kind == AppKind::Sonarr {
            fields.push(("animeStandardFormatSearch", json!(self.anime_standard_format_search)));
        }
        if ix.protocol == Protocol::Torrent {
            fields.push(("minimumSeeders", json!(ix.minimum_seeders.unwrap_or(p.minimum_seeders))));
            fields.push(("seedCriteria.seedRatio", json!(ix.seed_ratio)));
            fields.push(("seedCriteria.seedTime", json!(ix.seed_time)));
            if let Some(pack) = self.kind.pack_seed_field() {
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
            if self.kind.has_blocklist_flag() {
                fields.push(("rejectBlocklistedTorrentHashesWhileGrabbing", json!(self.reject_blocklisted)));
            }
        }
        Some(Wanted { indexer: ix, implementation, top, fields, with_pack, pack_field: self.kind.pack_seed_field() })
    }

    /// Whether a sync gives the app an entry for `ix` that searches: the app syncs
    /// (its level not `disabled`), `ix` is switched on, and the app should hold its entry (tags,
    /// categories). A disabled indexer's entry is kept with its searches off, so it goes nowhere.
    pub fn sends(&self, ix: &Indexer) -> bool {
        self.level != Level::Disabled && ix.enabled && self.wanted(ix).is_some()
    }

    /// The indexer id an entry of the app is dredgr's entry for, if it is one of ours.
    fn ours(&self, entry: &Value, known: &[(u64, u64)]) -> Option<u64> {
        let url = field(entry, "baseUrl")?.as_str()?;
        let trimmed = url.trim_end_matches('/');
        let (base, id) = trimmed.rsplit_once('/')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id: u64 = id.parse().ok()?;
        if base.eq_ignore_ascii_case(self.dredgr_url.trim_end_matches('/')) {
            return Some(id);
        }
        let entry_id = entry.get("id").and_then(Value::as_u64)?;
        known.contains(&(entry_id, id)).then_some(id)
    }
}

/// The requests that bring `app` in line: `actual` is the app's indexer list, `schema` its
/// indexer schema (the entries new ones are made from), `known` the (app entry id, indexer id)
/// pairs dredgr wrote before.
pub fn plan(app: &App, indexers: &[Indexer], actual: &[Value], schema: &[Value], known: &[(u64, u64)]) -> Plan {
    plan_keyed(app, indexers, actual, schema, known, &[])
}

/// [`plan`], with the app's entries (by entry id) that may hold another key than dredgr's
/// (`stale`: dredgr's key changed since it wrote them, or dredgr never wrote them). The app
/// never shows the key, so these are written again: in a full sync with the rest of the
/// entry's values; at `addOnly`, where entries are otherwise left as the app has them, the key
/// alone, since an entry with a wrong key cannot search at all.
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
        write(&mut entry, w, Some(format!("{}{SUFFIX}", w.indexer.name)), false);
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
    write(&mut entry, &w, Some(format!("{}{SUFFIX}", probe.name)), false);
    Some(entry)
}

/// Write `w`'s values into `entry`; whether anything changed. The name: `name` when given (a new
/// entry), else the indexer's when the entry's name is one dredgr gave (ends in [`SUFFIX`]). A
/// masked key counts as dredgr's unless `stale_key`.
fn write(entry: &mut Value, w: &Wanted<'_>, name: Option<String>, stale_key: bool) -> bool {
    let Some(o) = entry.as_object_mut() else { return false };
    let mut changed = false;
    let new = name.is_some();
    let name = name.or_else(|| {
        o.get("name")
            .and_then(Value::as_str)
            .filter(|n| n.ends_with(SUFFIX))
            .map(|_| format!("{}{SUFFIX}", w.indexer.name))
    });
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

/// Equal as the app stores them: numbers by value (`1` and `1.0`), number lists as sets.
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

/// An entry's field value by name.
pub fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    entry.get("fields")?.as_array()?.iter().find(|f| f.get("name").and_then(Value::as_str) == Some(name))?.get("value")
}

pub mod run;
pub mod status;

#[cfg(test)]
mod tests;
