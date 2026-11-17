//! What a Prowlarr backup becomes in dredgr (IM-b1, D-191): [`plan`] turns a [`Backup`] into the
//! rows dredgr would hold (tags, sync profiles, indexers, apps, the apps' entries, the last day's
//! queries and grabs, the service settings and the API key) and a report of everything it does
//! not take or takes changed, with the reason. Nothing is written here: applying a plan is
//! IM-b2's.
//!
//! - Ids are kept (indexers, apps, tags, profiles): the apps' entries point at
//!   `{url}/{indexer id}/api`, and the sync's known pairs are Prowlarr's mappings.
//! - Every indexer and app goes through the API's own checks (`native::indexers::configure`,
//!   `native::apps::configure`): an import holds nothing the API would refuse.
//! - A definition's select is kept by Prowlarr as the option's place in Prowlarr's own order of
//!   the option keys, not the file's ([`prowlarr_order`]).
//! - What dredgr cannot do yet is reported, not guessed: native trackers until their NT step,
//!   proxies until PX-c (an indexer Prowlarr reached through a proxy is imported switched off,
//!   so it does not reach the site from the user's own address), apps other than Sonarr and
//!   Radarr.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use serde_json::Value;

use super::{Backup, CONFIG_XML, TABLES, Use as TableUse};
use crate::catalogue::Summary;
use crate::config::IndexerConfig;
use crate::limits::{KEPT_S, Use};
use crate::native::apps::{AppInput, AppKind, SyncLevel};
use crate::native::indexers::{GenericInput, IndexerInput, IndexerKind, LimitsUnit, SettingInput, TorrentOptionsInput};
use crate::settings::{Name, Values};
use crate::store::apps::{App, DEFAULT_PROFILE, Entry, SyncProfile, key_digest};

/// What a backup becomes.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Prowlarr's API key (`config.xml`): the apps' entries carry it, so they keep working.
    pub api_key: Option<String>,
    /// Service settings, each checked by [`Values::set`].
    pub settings: Vec<(Name, String)>,
    /// Tags with their ids and labels as stored.
    pub tags: Vec<(u32, String)>,
    /// Sync profiles with their ids; Prowlarr's profile 1 is dredgr's default.
    pub profiles: Vec<SyncProfile>,
    /// Indexers with their ids, made by the API's checks.
    pub indexers: Vec<IndexerConfig>,
    /// Apps with their ids, made by the API's checks.
    pub apps: Vec<App>,
    /// Per app id, the entries it holds of imported indexers (the sync's known pairs), the key
    /// digest that of the key Prowlarr wrote into them (its own API key).
    pub entries: Vec<(u32, Vec<Entry>)>,
    /// The last day's queries and grabs of imported indexers, oldest first, as the limits count
    /// them (`store::uses`).
    pub uses: Vec<(u32, Use, i64)>,
    /// What is not imported, or imported changed, and why.
    pub notes: Vec<Note>,
}

/// One line of the import's report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// What it is about: `indexer 7 (FileList)`, `app 3 (Lidarr)`, `config.xml EnableSsl`.
    pub subject: String,
    pub outcome: Outcome,
    pub why: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not taken into dredgr.
    NotImported,
    /// Taken, with a difference the user should know of.
    Changed,
}

/// The order Prowlarr gives a select's options, as indexes into `options` (the definition's
/// order), or None when a key holds a character the model below does not cover.
///
/// Prowlarr keeps a select's value as the option's place in this order (recorded: every select
/// of the 579 definitions in the corpus run's schemas, `compare_backup::replay`). It is the keys
/// sorted as .NET compares text on Linux (ICU's root collation, punctuation not ignored): at the
/// first level white space, then punctuation and symbols in the collation's order, then digits,
/// then letters ignoring case; ties broken by case, lower first. Modelled for printable ASCII,
/// which every upstream key is (`_`, `-`, `@` and the order they take against digits and letters
/// recorded); a key with anything else is not guessed.
pub fn prowlarr_order(options: &[(String, String)]) -> Option<Vec<usize>> {
    // The collation's order of ASCII's white space, punctuation and symbols.
    const VARIABLE: &[u8] = b" _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    fn primary(b: u8) -> Option<u16> {
        if let Some(i) = VARIABLE.iter().position(|&v| v == b) {
            return Some(i as u16);
        }
        match b {
            b'0'..=b'9' => Some(100 + u16::from(b - b'0')),
            b'a'..=b'z' => Some(200 + u16::from(b - b'a')),
            b'A'..=b'Z' => Some(200 + u16::from(b - b'A')),
            _ => None,
        }
    }
    let mut keyed = Vec::with_capacity(options.len());
    for (i, (key, _)) in options.iter().enumerate() {
        let first: Vec<u16> = key.bytes().map(primary).collect::<Option<_>>()?;
        let case: Vec<bool> = key.bytes().map(|b| b.is_ascii_uppercase()).collect();
        keyed.push((first, case, i));
    }
    keyed.sort();
    Some(keyed.into_iter().map(|(_, _, i)| i).collect())
}

/// The implementations Prowlarr runs through a definition or the generic protocols.
const CARDIGANN: &str = "Cardigann";

/// Proxy implementations that carry every request (FlareSolverr only solves challenges).
const PROXIES: [&str; 3] = ["Http", "Socks4", "Socks5"];

/// Turn `backup` into dredgr's rows. `definition` finds a definition by its id (the catalogue);
/// `now` (unix seconds) bounds the history kept for the limits.
pub fn plan(backup: &Backup, definition: impl Fn(&str) -> Option<Arc<Summary>>, now: i64) -> Plan {
    planned(backup, &definition, now)
}

/// [`plan`]'s work, compiled once: each caller's lookup is its own closure type, and a generic
/// body would be one copy of the planner (~55 KB) per caller (D-193).
fn planned(backup: &Backup, definition: &dyn Fn(&str) -> Option<Arc<Summary>>, now: i64) -> Plan {
    let mut out = Plan::default();
    let mut note = |subject: String, outcome: Outcome, why: String| out.notes.push(Note { subject, outcome, why });
    // Read back while planning (names taken, ids known); moved into `out` at the end.
    let (mut settings, mut tags, mut profiles, mut indexers, mut apps) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());

    // config.xml.
    let xml = |k: &str| backup.config_xml.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    let api_key = xml("ApiKey").filter(|k| !k.is_empty()).map(str::to_string);
    let mut values = Values::default();
    let port = xml("Port").filter(|p| !p.is_empty());
    let bind = xml("BindAddress").unwrap_or("*");
    let port_text = port.unwrap_or("9696");
    let ip = match bind {
        "*" | "" => Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        b => b.parse::<IpAddr>().ok(),
    };
    match (ip, port_text.parse::<u16>()) {
        (Some(ip), Ok(p)) => {
            let listen = SocketAddr::new(ip, p).to_string();
            match values.set(Name::Listen, &listen) {
                Ok(()) => {
                    settings.push((Name::Listen, listen.clone()));
                    if bind == "*" {
                        note("config.xml BindAddress".into(), Outcome::Changed, format!("Prowlarr listened on every address (*); dredgr listens on {listen}, every IPv4 address (give [::]:{p} for IPv6 too)"));
                    }
                }
                Err(why) => note("config.xml Port".into(), Outcome::NotImported, why),
            }
        }
        _ => note("config.xml BindAddress, Port".into(), Outcome::NotImported, format!("{bind:?} and {port_text:?} are not an address and port")),
    }
    if let Some(base) = xml("UrlBase").filter(|b| !b.is_empty()) {
        match values.set(Name::UrlBase, base) {
            Ok(()) => settings.push((Name::UrlBase, values.text(Name::UrlBase))),
            Err(why) => note("config.xml UrlBase".into(), Outcome::NotImported, why),
        }
    }
    if let Some(level) = xml("LogLevel") {
        note("config.xml LogLevel".into(), Outcome::NotImported, format!("{level:?}: dredgr's log levels come with OP-a"));
    }
    let ssl = xml("EnableSsl").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    for (key, value) in &backup.config_xml {
        let Some((_, use_, why)) = CONFIG_XML.iter().find(|(k, _, _)| k == key) else {
            note(format!("config.xml {key}"), Outcome::NotImported, "a setting this importer does not know".into());
            continue;
        };
        let shown = match key.as_str() {
            "EnableSsl" => ssl,
            "SslPort" | "SslCertPath" | "SslCertPassword" => ssl && !value.is_empty(),
            "AuthenticationMethod" => !matches!(value.trim(), "" | "None" | "External"),
            "AuthenticationRequired" => false,
            _ => !value.trim().is_empty(),
        };
        if *use_ == TableUse::Reported && shown {
            note(format!("config.xml {key}"), Outcome::NotImported, (*why).to_string());
        }
    }

    // The Config table: certificate validation and the global proxy.
    let config = |k: &str| backup.config.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    if let Some(v) = config("certificatevalidation") {
        let word = lower_first(v);
        match values.set(Name::CertificateValidation, &word) {
            Ok(()) => settings.push((Name::CertificateValidation, word)),
            Err(why) => note("certificate validation".into(), Outcome::NotImported, why),
        }
    }
    let global_proxy = config("proxyenabled").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let bypass: Vec<String> = config("proxybypassfilter").unwrap_or("").split([',', ';']).map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    if global_proxy {
        note(
            "the global proxy".into(),
            Outcome::NotImported,
            format!("{} {}:{}: dredgr's proxies come with PX-c; indexers Prowlarr reached through it are imported switched off", config("proxytype").unwrap_or("?"), config("proxyhostname").unwrap_or("?"), config("proxyport").unwrap_or("?")),
        );
    }

    // Tags.
    for (id, label) in &backup.tags {
        match crate::store::tags::label(label) {
            Ok(l) if tags.iter().any(|(_, t): &(u32, String)| *t == l) => note(format!("tag {id} ({label})"), Outcome::NotImported, "another tag has its label (letter case aside)".into()),
            Ok(l) => tags.push((*id, l)),
            Err(why) => note(format!("tag {id} ({label})"), Outcome::NotImported, why.to_string()),
        }
    }
    let tag_ids: Vec<u32> = tags.iter().map(|(id, _)| *id).collect();
    let known_tags = |given: &[u32]| -> Vec<u32> { given.iter().copied().filter(|t| tag_ids.contains(t)).collect() };

    // Sync profiles.
    for p in &backup.sync_profiles {
        let Ok(minimum_seeders) = u32::try_from(p.minimum_seeders) else {
            note(format!("sync profile {} ({})", p.id, p.name), Outcome::NotImported, format!("minimum seeders {} is not a count", p.minimum_seeders));
            continue;
        };
        let name = p.name.trim();
        if name.is_empty() || profiles.iter().any(|q: &SyncProfile| q.name.to_lowercase() == name.to_lowercase()) {
            note(format!("sync profile {} ({})", p.id, p.name), Outcome::NotImported, "its name is empty or another profile's".into());
            continue;
        }
        profiles.push(SyncProfile { id: p.id, name: name.to_string(), profile: crate::sync::Profile { rss: p.enable_rss, automatic: p.enable_automatic_search, interactive: p.enable_interactive_search, minimum_seeders }, indexers: Vec::new() });
    }

    // Proxies: which tags send an indexer through one.
    let mut proxied: Vec<(u32, String)> = Vec::new();
    for p in &backup.proxies {
        let what = if PROXIES.contains(&p.implementation.as_str()) { "dredgr's proxies come with PX-c; the indexers sharing its tags are imported switched off" } else { "FlareSolverr comes with PX-b and PX-c; its indexers are imported and asked directly" };
        note(format!("proxy {} ({})", p.id, p.name), Outcome::NotImported, format!("{}: {what}", p.implementation));
        if PROXIES.contains(&p.implementation.as_str()) {
            proxied.extend(p.tags.iter().map(|t| (*t, p.name.clone())));
        }
    }

    // Indexers.
    let profile_ids: Vec<u32> = profiles.iter().map(|p| p.id).collect();
    for ix in &backup.indexers {
        let subject = format!("indexer {} ({})", ix.id, ix.name);
        let mut changes = Vec::new();
        let summary = if ix.implementation == CARDIGANN {
            let id = ix.settings.get("definitionFile").and_then(Value::as_str).unwrap_or("");
            match definition(id) {
                Some(s) => Some(s),
                None => {
                    note(subject, Outcome::NotImported, format!("Prowlarr's definition {id:?} is not among dredgr's definitions"));
                    continue;
                }
            }
        } else {
            None
        };
        let kind = match ix.implementation.as_str() {
            CARDIGANN => IndexerKind::Definition,
            "Torznab" => IndexerKind::Torznab,
            "Newznab" => IndexerKind::Newznab,
            other => {
                note(subject, Outcome::NotImported, format!("Prowlarr runs it with its own code ({other}); dredgr has none for it yet (native trackers come with the NT steps)"));
                continue;
            }
        };
        let mut input = indexer_input(ix, kind, summary.as_deref(), &mut changes);
        input.tags = Some(known_tags(&ix.tags));
        if !profile_ids.contains(&ix.app_profile_id) {
            changes.push(format!("its sync profile {} is not imported: it has the default", ix.app_profile_id));
            input.sync_profile_id = Some(DEFAULT_PROFILE);
        }
        if ix.enable {
            let through = proxied.iter().find(|(t, _)| ix.tags.contains(t)).map(|(_, n)| format!("the proxy {n}"));
            let through = through.or_else(|| (global_proxy && !bypassed(host_of(input.base_url.as_deref().or(summary.as_ref().and_then(|s| s.links.first().map(String::as_str))).unwrap_or("")), &bypass)).then(|| "the global proxy".to_string()));
            if let Some(through) = through {
                input.enable = Some(false);
                changes.push(format!("Prowlarr reached it through {through}; switched off until dredgr has proxies (PX-c), so it does not reach the site from this machine's own address"));
            }
        }
        if ix.download_client_id != 0 {
            changes.push(format!("Prowlarr sent its grabs to download client {}; dredgr answers the apps' grabs only", ix.download_client_id));
        }
        let taken = |n: &str| indexers.iter().any(|c: &IndexerConfig| c.name.trim().to_lowercase() == n.to_lowercase());
        match crate::native::indexers::configure(&input, None, summary.as_deref(), taken) {
            Ok(mut cfg) => {
                cfg.id = ix.id;
                indexers.push(cfg);
                for c in changes {
                    note(subject.clone(), Outcome::Changed, c);
                }
            }
            Err(p) => note(subject, Outcome::NotImported, p.detail),
        }
    }

    // Apps.
    let default_dredgr_url = format!("http://localhost:{}{}", values.listen.port(), values.url_base);
    for a in &backup.apps {
        let subject = format!("app {} ({})", a.id, a.name);
        let kind = match a.implementation.as_str() {
            "Sonarr" => AppKind::Sonarr,
            "Radarr" => AppKind::Radarr,
            other => {
                note(subject, Outcome::NotImported, format!("dredgr syncs Sonarr and Radarr; {other} comes later (Lidarr and Whisparr with AR-a)"));
                continue;
            }
        };
        let s = &a.settings;
        let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
        let cats = |k: &str| s.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|c| c.as_u64().and_then(|c| u32::try_from(c).ok())).collect::<Vec<u32>>());
        let flag = |k: &str| s.get(k).and_then(Value::as_bool);
        let level = match a.sync_level {
            0 => SyncLevel::Disabled,
            1 => SyncLevel::AddOnly,
            2 => SyncLevel::FullSync,
            n => {
                note(subject, Outcome::NotImported, format!("sync level {n} is not one Prowlarr has"));
                continue;
            }
        };
        let sonarr = kind == AppKind::Sonarr;
        let input = AppInput {
            name: a.name.clone(),
            kind,
            sync_level: Some(level),
            base_url: text("baseUrl"),
            api_key: text("apiKey"),
            dredgr_url: text("prowlarrUrl"),
            sync_categories: cats("syncCategories"),
            anime_sync_categories: cats("animeSyncCategories").filter(|_| sonarr),
            anime_standard_format_search: flag("syncAnimeStandardFormatSearch").filter(|_| sonarr),
            reject_blocklisted_torrent_hashes: flag("syncRejectBlocklistedTorrentHashesWhileGrabbing"),
            tags: Some(known_tags(&a.tags)),
        };
        if apps.iter().any(|o: &App| o.name.to_lowercase() == a.name.trim().to_lowercase()) {
            note(subject, Outcome::NotImported, "another app has its name".into());
            continue;
        }
        match crate::native::apps::configure(input, None, || default_dredgr_url.clone()) {
            Ok(mut app) => {
                app.id = a.id;
                apps.push(app);
            }
            Err(p) => note(subject, Outcome::NotImported, p.detail),
        }
    }

    // The apps' entries: Prowlarr's mappings of imported apps and indexers. An entry of an
    // indexer not imported is deleted by the app's first sync (D-187 (3)).
    let key = key_digest(api_key.as_deref().unwrap_or(""));
    for app in &apps {
        let mut entries = Vec::new();
        for m in backup.mappings.iter().filter(|m| m.app_id == app.id) {
            if indexers.iter().any(|i| i.id == m.indexer_id) {
                entries.push(Entry { entry: u64::from(m.remote_indexer_id), indexer: m.indexer_id, key });
            } else if app.level != crate::sync::Level::Disabled {
                let name = backup.indexers.iter().find(|i| i.id == m.indexer_id).map_or("?", |i| i.name.as_str());
                note(format!("indexer {} ({name})", m.indexer_id), Outcome::NotImported, format!("its entry {} in {} is deleted at dredgr's first sync of that app", m.remote_indexer_id, app.name));
            }
        }
        entries.sort_by_key(|e| e.entry);
        out.entries.push((app.id, entries));
    }

    // The last day's queries and grabs of imported indexers (History's kinds as recorded,
    // D-188 (2): 1 a grab, 2 a query, 3 an app's query without terms; the others count nothing).
    for e in &backup.history {
        let kind = match e.kind {
            1 => Use::Grab,
            2 | 3 => Use::Query,
            _ => continue,
        };
        if e.at > now - KEPT_S && e.at <= now && indexers.iter().any(|i| i.id == e.indexer_id) {
            out.uses.push((e.indexer_id, kind, e.at));
        }
    }
    out.uses.sort_by_key(|u| u.2);

    // Prowlarr's tables with rows dredgr does not take.
    for (table, rows) in &backup.tables {
        match TABLES.iter().find(|(t, _, _)| t == table) {
            Some((_, TableUse::Reported, why)) if *rows > 0 => note(format!("table {table}"), Outcome::NotImported, format!("rows: {rows}; {why}")),
            Some(_) => {}
            None => note(format!("table {table}"), Outcome::NotImported, format!("rows: {rows}; a table this importer does not know")),
        }
    }

    out.api_key = api_key;
    out.settings = settings;
    out.tags = tags;
    out.profiles = profiles;
    out.indexers = indexers;
    out.apps = apps;
    out
}

/// `DisabledForLocalAddresses` as dredgr writes it: `disabledForLocalAddresses`.
fn lower_first(v: &str) -> String {
    let mut c = v.chars();
    c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default()
}

/// The host of an address, lower case, without port or brackets.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    host.to_ascii_lowercase()
}

/// Whether the global proxy's bypass list lets `host` go direct: an entry is a host, `*` any run
/// of characters (`*.example.org`, `192.168.1.*`).
fn bypassed(host: String, bypass: &[String]) -> bool {
    fn matches(p: &[u8], h: &[u8]) -> bool {
        match p.split_first() {
            None => h.is_empty(),
            Some((b'*', rest)) => (0..=h.len()).any(|i| matches(rest, &h[i..])),
            Some((c, rest)) => h.first() == Some(c) && matches(rest, &h[1..]),
        }
    }
    !host.is_empty() && bypass.iter().any(|p| matches(p.as_bytes(), host.as_bytes()))
}

/// A number as `u32`, or a change noted.
fn count(v: Option<&Value>, what: &str, changes: &mut Vec<String>) -> Option<u32> {
    let v = v.filter(|v| !v.is_null())?;
    let n = v.as_u64().and_then(|n| u32::try_from(n).ok());
    if n.is_none() {
        changes.push(format!("{what} {v} is not a count: left unset"));
    }
    n
}

/// Prowlarr's indexer as the API's input: settings, options, tags as Prowlarr has them; what
/// cannot be carried over noted in `changes`.
fn indexer_input(ix: &super::Indexer, kind: IndexerKind, summary: Option<&Summary>, changes: &mut Vec<String>) -> IndexerInput {
    let s = &ix.settings;
    let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
    let base = s.get("baseSettings");
    let limit = |k: &str, changes: &mut Vec<String>| count(base.and_then(|b| b.get(k)), k, changes);
    let query_limit = limit("queryLimit", changes);
    let grab_limit = limit("grabLimit", changes);
    let limits_unit = match base.and_then(|b| b.get("limitsUnit")).and_then(Value::as_u64) {
        Some(1) => Some(LimitsUnit::Hour),
        _ => None,
    };
    let torrent = (kind != IndexerKind::Newznab).then(|| {
        let t = s.get("torrentBaseSettings");
        let get = |k: &str| t.and_then(|t| t.get(k));
        let seed_ratio = get("seedRatio").filter(|v| !v.is_null()).and_then(|v| {
            let r = v.as_f64();
            if r.is_none() {
                changes.push(format!("seedRatio {v} is not a number: left unset"));
            }
            r
        });
        TorrentOptionsInput {
            minimum_seeders: count(get("appMinimumSeeders"), "appMinimumSeeders", changes),
            seed_ratio,
            seed_time_minutes: count(get("seedTime"), "seedTime", changes),
            pack_seed_time_minutes: count(get("packSeedTime"), "packSeedTime", changes),
            prefer_magnet_url: get("preferMagnetUrl").and_then(Value::as_bool),
        }
    });
    let usenet = kind == IndexerKind::Newznab;
    let mut input = IndexerInput {
        name: ix.name.clone(),
        kind,
        definition: None,
        base_url: text("baseUrl").filter(|u| !u.is_empty()),
        settings: None,
        generic: None,
        request_timeout_seconds: None,
        tags: None,
        sync_profile_id: Some(ix.app_profile_id),
        enable: Some(ix.enable),
        priority: Some(u32::try_from(ix.priority).unwrap_or(0)),
        torrent,
        query_limit,
        grab_limit,
        limits_unit,
        // Kept only where it differs from the kind's default (an API-made indexer leaves it
        // unset); a Usenet indexer cannot have it off (D-189).
        redirect: (ix.redirect != usenet && !usenet).then_some(ix.redirect),
    };
    match summary {
        Some(def) => {
            input.definition = Some(def.id.clone());
            input.settings = Some(definition_settings(s.get("extraFieldData"), def, changes));
        }
        None => {
            input.generic = Some(GenericInput { api_path: text("apiPath").filter(|p| !p.is_empty()), api_key: text("apiKey").filter(|k| !k.is_empty()), additional_parameters: text("additionalParameters").filter(|a| !a.is_empty()) });
        }
    }
    input
}

/// A definition indexer's settings from Prowlarr's `extraFieldData`, by the definition's
/// declarations: a checkbox's `true`/`false`, a select's option by its place in Prowlarr's order
/// ([`prowlarr_order`]), text as written. What is null or missing takes the definition's default.
fn definition_settings(extra: Option<&Value>, def: &Summary, changes: &mut Vec<String>) -> Vec<SettingInput> {
    let mut out = Vec::new();
    let Some(extra) = extra.and_then(Value::as_object) else { return out };
    for (name, v) in extra {
        let Some(d) = def.settings.iter().find(|d| &d.name == name) else {
            if !name.starts_with("info") && !v.is_null() && v != "" {
                changes.push(format!("setting {name:?}: the definition has no such setting now: dropped"));
            }
            continue;
        };
        if d.kind.starts_with("info") || v.is_null() {
            continue;
        }
        let dropped = |why: String, changes: &mut Vec<String>| changes.push(format!("setting {name:?}: {why}: the definition's default is used"));
        let value = match (d.kind.as_str(), v) {
            ("checkbox", Value::Bool(b)) => Some(b.to_string()),
            ("select", Value::Number(n)) => match (prowlarr_order(&d.options), n.as_u64()) {
                (None, _) => {
                    dropped("Prowlarr keeps the option's place in its own order, which dredgr cannot work out for these option keys".into(), changes);
                    None
                }
                (Some(order), Some(i)) if (i as usize) < order.len() => Some(d.options[order[i as usize]].0.clone()),
                _ => {
                    dropped(format!("option {n} is not one of the definition's {}", d.options.len()), changes);
                    None
                }
            },
            ("select", Value::String(k)) if d.options.iter().any(|(o, _)| o == k) => Some(k.clone()),
            ("multi-select", _) => {
                dropped("a multi-select's form in Prowlarr's backup was never recorded (no upstream definition has one)".into(), changes);
                None
            }
            ("checkbox" | "select", other) => {
                dropped(format!("{other} is not a value it takes"), changes);
                None
            }
            (_, Value::String(t)) => Some(t.clone()),
            (_, Value::Number(n)) => Some(n.to_string()),
            (_, Value::Bool(b)) => Some(b.to_string()),
            (_, other) => {
                dropped(format!("{other} is not text"), changes);
                None
            }
        };
        if let Some(value) = value {
            out.push(SettingInput { name: name.clone(), value: Some(value) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::import::{App as PApp, Event, Indexer as PIndexer, Mapping, SyncProfile as PProfile};

    fn opts(keys: &[&str]) -> Vec<(String, String)> {
        keys.iter().map(|k| ((*k).to_string(), format!("label {k}"))).collect()
    }

    #[test]
    fn prowlarrs_order_of_option_keys() {
        // Letters (1337x's sort), punctuation before digits and `_` before `-`
        // (tribalmixes, internetarchive), `@` before letters (bibliotik): all recorded.
        assert_eq!(prowlarr_order(&opts(&["time", "seeders", "size"])), Some(vec![1, 2, 0]));
        assert_eq!(prowlarr_order(&opts(&["_", "8", "6", "1"])), Some(vec![0, 3, 2, 1]));
        assert_eq!(prowlarr_order(&opts(&["-", "_"])), Some(vec![1, 0]));
        assert_eq!(prowlarr_order(&opts(&["@relevance", "title", "added"])), Some(vec![0, 2, 1]));
        // Case: ignored first, then lower before upper; a prefix first; "10" before "9".
        assert_eq!(prowlarr_order(&opts(&["B", "a", "A", "ab"])), Some(vec![1, 2, 3, 0]));
        assert_eq!(prowlarr_order(&opts(&["9", "10"])), Some(vec![1, 0]));
        // Not modelled: not guessed.
        assert_eq!(prowlarr_order(&opts(&["a", "é"])), None);
        assert_eq!(prowlarr_order(&opts(&[])), Some(vec![]));
    }

    #[test]
    fn hosts_and_the_bypass_list() {
        assert_eq!(host_of("https://User@Example.ORG:8443/x?y"), "example.org");
        assert_eq!(host_of("http://[::1]:9696/"), "::1");
        let list = ["*.example.org".to_string(), "192.168.1.*".into(), "localhost".into()];
        assert!(bypassed("a.example.org".into(), &list));
        assert!(!bypassed("example.org".into(), &list));
        assert!(bypassed("192.168.1.20".into(), &list));
        assert!(!bypassed("192.168.10.2".into(), &list));
        assert!(bypassed("localhost".into(), &list));
        assert!(!bypassed(String::new(), &["*".into()]));
    }

    fn summary() -> Arc<Summary> {
        let s = |name: &str, kind: &str, default: Option<&str>, options: &[&str]| dredgr_engine::definition::Setting { name: name.into(), kind: kind.into(), label: None, default: default.map(Into::into), options: opts(options), defaults: Vec::new() };
        Arc::new(Summary {
            id: "site".into(),
            path: "site.yml".into(),
            name: "Site".into(),
            description: String::new(),
            language: "en-US".into(),
            privacy: None,
            links: vec!["https://site.example/".into()],
            settings: vec![
                s("username", "text", None, &[]),
                s("freeleech", "checkbox", Some("false"), &[]),
                s("sort", "select", Some("time"), &["time", "seeders", "size"]),
                s("order", "select", Some("desc"), &["desc", "asc"]),
                s("info_x", "info", None, &[]),
            ],
            verification: crate::coverage::Verification { level: 0, compared_with: None, declared: Vec::new(), stopped_by: None },
        })
    }

    fn indexer(id: u32, name: &str, implementation: &str, settings: Value) -> PIndexer {
        PIndexer { id, name: name.into(), implementation: implementation.into(), config_contract: String::new(), settings, enable: true, priority: 25, app_profile_id: 1, tags: Vec::new(), redirect: implementation == "Newznab", download_client_id: 0, added: None }
    }

    fn backup() -> Backup {
        Backup {
            version: "v2.7.0.5723".into(),
            config_xml: vec![("ApiKey".into(), "prowlarrkey".into()), ("Port".into(), "9797".into()), ("BindAddress".into(), "192.168.1.5".into()), ("UrlBase".into(), String::new())],
            sync_profiles: vec![PProfile { id: 1, name: "Standard".into(), enable_rss: true, enable_interactive_search: true, enable_automatic_search: true, minimum_seeders: 1 }],
            tags: vec![(1, "tv".into()), (2, "not a label".into()), (3, "TV".into())],
            indexers: vec![
                indexer(1, "Site", "Cardigann", json!({"definitionFile": "site", "extraFieldData": {"username": "me", "freeleech": true, "sort": 0, "order": 5, "info_x": "text", "gone": "x"}, "baseSettings": {"limitsUnit": 1, "grabLimit": 3}})),
                indexer(2, "Gone", "Cardigann", json!({"definitionFile": "nowhere"})),
                indexer(3, "Native", "FileList", json!({})),
                indexer(4, "Nzb", "Newznab", json!({"baseUrl": "https://nzb.example", "apiPath": "/api", "apiKey": "k", "additionalParameters": ""})),
                PIndexer { priority: 0, ..indexer(5, "Bad", "Torznab", json!({"baseUrl": "https://t.example"})) },
                PIndexer { tags: vec![1, 2], app_profile_id: 9, ..indexer(6, "Feed", "Torznab", json!({"baseUrl": "https://feed.example", "apiKey": "", "torrentBaseSettings": {"seedRatio": 2.5, "seedTime": -3, "preferMagnetUrl": true}})) },
            ],
            apps: vec![
                PApp { id: 1, name: "Sonarr".into(), implementation: "Sonarr".into(), config_contract: String::new(), settings: json!({"prowlarrUrl": "http://dredgr:9797/", "baseUrl": "http://sonarr:8989", "apiKey": "sk", "syncCategories": [5000], "animeSyncCategories": [5070]}), sync_level: 2, tags: vec![] },
                PApp { id: 2, name: "Radarr".into(), implementation: "Radarr".into(), config_contract: String::new(), settings: json!({"baseUrl": "http://radarr:7878", "apiKey": "rk", "animeSyncCategories": [1]}), sync_level: 0, tags: vec![1, 2] },
                PApp { id: 3, name: "Sonarr2".into(), implementation: "Sonarr".into(), config_contract: String::new(), settings: json!({"baseUrl": "http://sonarr2:8989"}), sync_level: 2, tags: vec![] },
            ],
            mappings: vec![
                Mapping { indexer_id: 1, app_id: 1, remote_indexer_id: 40, remote_indexer_name: None },
                Mapping { indexer_id: 3, app_id: 1, remote_indexer_id: 41, remote_indexer_name: None },
                Mapping { indexer_id: 3, app_id: 2, remote_indexer_id: 7, remote_indexer_name: None },
            ],
            history: vec![
                Event { indexer_id: 1, at: 1000, kind: 2, successful: true },
                Event { indexer_id: 1, at: 100_000 - 86_400, kind: 1, successful: true },
                Event { indexer_id: 1, at: 99_000, kind: 1, successful: false },
                Event { indexer_id: 1, at: 98_000, kind: 3, successful: true },
                Event { indexer_id: 1, at: 98_500, kind: 4, successful: true },
                Event { indexer_id: 3, at: 99_500, kind: 2, successful: true },
                Event { indexer_id: 4, at: 100_001, kind: 2, successful: true },
            ],
            ..Backup::default()
        }
    }

    fn notes_of<'a>(p: &'a Plan, subject: &str) -> Vec<(Outcome, &'a str)> {
        p.notes.iter().filter(|n| n.subject == subject).map(|n| (n.outcome, n.why.as_str())).collect()
    }

    #[test]
    fn a_backup_planned() {
        let def = summary();
        let p = plan(&backup(), |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        assert_eq!((p.api_key.as_deref(), p.settings.clone()), (Some("prowlarrkey"), vec![(Name::Listen, "192.168.1.5:9797".to_string())]));
        assert_eq!(p.tags, [(1, "tv".to_string())]);
        assert_eq!(notes_of(&p, "tag 2 (not a label)").len(), 1);
        assert_eq!(notes_of(&p, "tag 3 (TV)").len(), 1);

        // The definition indexer: select 0 is Prowlarr's first key ("seeders"), not the file's;
        // an index past the options keeps the default; info texts and a setting the definition
        // lost are not carried.
        let ix: Vec<u32> = p.indexers.iter().map(|i| i.id).collect();
        assert_eq!(ix, [1, 4, 6]);
        let site = &p.indexers[0];
        assert_eq!(site.settings, [("username".to_string(), "me".to_string()), ("freeleech".into(), "true".into()), ("sort".into(), "seeders".into())]);
        assert_eq!((site.base_url.as_str(), site.options.grab_limit, site.options.limits_unit), ("https://site.example/", Some(3), crate::config::LimitsUnit::Hour));
        let site_notes = notes_of(&p, "indexer 1 (Site)");
        assert!(site_notes.iter().any(|(o, w)| *o == Outcome::Changed && w.contains("\"order\"") && w.contains("option 5")), "{site_notes:?}");
        assert!(site_notes.iter().any(|(_, w)| w.contains("\"gone\"")), "{site_notes:?}");
        assert!(!site_notes.iter().any(|(_, w)| w.contains("info_x")));
        assert!(notes_of(&p, "indexer 2 (Gone)")[0].1.contains("\"nowhere\""));
        assert_eq!(notes_of(&p, "indexer 5 (Bad)"), [(Outcome::NotImported, "priority: give 1 (the first choice) to 50.")]);
        // Newznab: redirect is its default (on), no torrent options.
        let nzb = &p.indexers[1];
        assert_eq!((nzb.options.redirect, nzb.options.redirect_on(true), nzb.newznab.as_ref().map(|g| (g.api_key.as_deref(), g.additional_parameters.as_deref()))), (None, true, Some((Some("k"), None))));
        // Tags and profiles not imported are left out; an unreadable seed time is reported.
        let feed = &p.indexers[2];
        assert_eq!((feed.tags.clone(), feed.sync_profile, feed.options.seed_ratio, feed.options.seed_time_minutes, feed.options.prefer_magnet_url), (vec![1], DEFAULT_PROFILE, Some(2.5), None, true));
        assert_eq!(feed.torznab.as_ref().map(|g| g.api_key.clone()), Some(None));
        let feed_notes = notes_of(&p, "indexer 6 (Feed)");
        assert!(feed_notes.iter().any(|(_, w)| w.contains("sync profile 9")) && feed_notes.iter().any(|(_, w)| w.contains("seedTime -3")), "{feed_notes:?}");

        // Apps: Radarr gets no anime categories; an app without a key is refused by the API's
        // check; dredgr's address defaults to the imported port.
        assert_eq!(p.apps.iter().map(|a| (a.id, a.dredgr_url.as_str(), a.anime_categories.clone(), a.tags.clone())).collect::<Vec<_>>(), [(1, "http://dredgr:9797", vec![5070], vec![]), (2, "http://localhost:9797", vec![], vec![1])]);
        assert!(notes_of(&p, "app 3 (Sonarr2)")[0].1.starts_with("apiKey"));
        // Entries of imported indexers, with the digest of Prowlarr's key; the native tracker's
        // entry in the full-sync app is reported as going, the disabled app's is not.
        assert_eq!(p.entries, [(1, vec![Entry { entry: 40, indexer: 1, key: key_digest("prowlarrkey") }]), (2, vec![])]);
        assert_eq!(notes_of(&p, "indexer 3 (Native)").len(), 2, "{:?}", p.notes);
        assert!(notes_of(&p, "indexer 3 (Native)")[1].1.contains("entry 41 in Sonarr"));
        // The last day of imported indexers, oldest first: not older than a day, not after now,
        // not a kind that counts nothing.
        assert_eq!(p.uses, [(1, Use::Query, 98_000), (1, Use::Grab, 99_000)]);
    }

    #[test]
    fn proxied_indexers_are_switched_off() {
        let mut b = backup();
        b.config = vec![("proxyenabled".into(), "True".into()), ("proxytype".into(), "Socks5".into()), ("proxybypassfilter".into(), "feed.example".into()), ("certificatevalidation".into(), "Disabled".into())];
        b.proxies = vec![super::super::Proxy { id: 1, name: "P".into(), implementation: "Http".into(), settings: json!({}), tags: vec![1] }, super::super::Proxy { id: 2, name: "F".into(), implementation: "FlareSolverr".into(), settings: json!({}), tags: vec![5] }];
        b.indexers[3].tags = vec![5];
        let def = summary();
        let p = plan(&b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let on: Vec<(u32, bool)> = p.indexers.iter().map(|i| (i.id, i.options.enable)).collect();
        // The site (global proxy, its link not bypassed) and the newznab site (global proxy;
        // FlareSolverr only solves challenges) off; the feed bypassed but holding the proxy's tag.
        assert_eq!(on, [(1, false), (4, false), (6, false)]);
        assert!(notes_of(&p, "indexer 6 (Feed)").iter().any(|(_, w)| w.contains("the proxy P")));
        assert!(notes_of(&p, "indexer 1 (Site)").iter().any(|(_, w)| w.contains("the global proxy")));
        assert!(p.settings.contains(&(Name::CertificateValidation, "disabled".into())));
        b.indexers[5].tags = vec![];
        let p = plan(&b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        assert_eq!(p.indexers.iter().map(|i| (i.id, i.options.enable)).collect::<Vec<_>>(), [(1, false), (4, false), (6, true)]);
    }
}
