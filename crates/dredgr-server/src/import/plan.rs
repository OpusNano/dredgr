//! What a Prowlarr backup becomes in dredgr: [`plan`] turns a [`Backup`] into the
//! rows dredgr would hold (tags, sync profiles, indexers, apps, the apps' entries, the last day's
//! queries and grabs, the service settings and the API key) and a report of everything it does
//! not take or takes changed, with the reason. Nothing is written here: applying a plan is
//! [`super::apply`]'s.
//!
//! - Ids are kept (indexers, apps, tags, profiles): the apps' entries point at
//!   `{url}/{indexer id}/api`, and the sync's known pairs are Prowlarr's mappings.
//! - Every indexer and app goes through the API's own checks (`native::indexers::configure`,
//!   `native::apps::configure`): an import holds nothing the API would refuse.
//! - A definition's select is kept by Prowlarr as the option's place in Prowlarr's own order of
//!   the option keys, not the file's ([`prowlarr_order`]).
//! - Proxies, FlareSolverrs and the global proxy are imported, each through the
//!   API's own checks, the proxies with Prowlarr's ids (the one of lowest id sharing a tag
//!   carries an indexer, in both). An indexer whose requests would then go another way than
//!   Prowlarr sent them (its proxy or the global proxy not imported) is imported switched off,
//!   so it does not reach the site from the user's own address.
//! - A tracker Prowlarr runs with its own code is imported as dredgr's native tracker of that
//!   name, its settings read by the names Prowlarr stores ([`native_settings`]).
//! - What dredgr cannot do is reported, not guessed.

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
    /// The key of the download links Prowlarr minted (its `Config` table's
    /// `downloadprotectionkey`): the links the apps still hold are served with it.
    pub prowlarr_link_key: Option<String>,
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
    /// Proxies and FlareSolverrs with their ids, made by the API's checks.
    pub proxies: Vec<crate::proxy::Configured>,
    /// The login sessions Prowlarr held for imported definition indexers, unexpired,
    /// and native trackers (AvistaZ's family's token), by indexer id: written bound to
    /// the indexer as imported, so its first search needs no login (none for a captcha site,
    /// whose login waits for the user).
    pub sessions: Vec<(u32, crate::store::sessions::Cookies)>,
    /// Prowlarr's Webhook notifications with their ids, made by the API's checks.
    pub webhooks: Vec<crate::store::webhooks::Webhook>,
    /// The web interface's user: its username and Prowlarr's PBKDF2 hash as
    /// `auth::Hash::text` writes it, rehashed at its first good sign-in.
    pub user: Option<crate::auth::User>,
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

/// Prowlarr's FlareSolverr: it solves challenges; every other implementation carries requests.
const SOLVER: &str = "FlareSolverr";

/// Trackers Prowlarr 2.7 ran with its own code and has marked obsolete: its schema no longer
/// offers them (`IndexerFactory.GetDefaultDefinitions` skips them; golden
/// `redirect/redirect.json` lists none). Each has the definition that took its place
/// (dredgr runs those, coverage L3), or none: the site closed, cannot be used, or no
/// definition replaced it.
const RETIRED: &[(&str, Option<&str>)] = &[
    ("SceneTime", Some("`scenetime-api` (it asks for the site's API key)")),
    ("HDSpace", Some("`hdspace` (or `hdspacecookie`)")),
    ("FunFile", Some("`funfile`")),
    ("CGPeers", Some("`cgpeers`")),
    ("PornoLab", Some("`pornolab`")),
    ("Xthor", None),
    ("Rarbg", None),
    ("BinSearch", None),
    ("Shizaproject", None),
    ("Animedia", None),
    ("ZonaQ", None),
];

/// A backup's indexer that runs on a definition dredgr does not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lacking {
    pub indexer: u32,
    pub name: String,
    /// Prowlarr's `definitionFile`: the definition's id.
    pub definition: String,
}

/// The backup's definition indexers whose definition `has` does not find, in the backup's order.
pub fn lacking(backup: &Backup, has: &dyn Fn(&str) -> bool) -> Vec<Lacking> {
    backup
        .indexers
        .iter()
        .filter(|ix| ix.implementation == CARDIGANN)
        .map(|ix| Lacking { indexer: ix.id, name: ix.name.clone(), definition: definition_file(ix).to_string() })
        .filter(|l| !has(&l.definition))
        .collect()
}

fn definition_file(ix: &super::Indexer) -> &str {
    ix.settings.get("definitionFile").and_then(Value::as_str).unwrap_or("")
}

/// Turn `backup` into dredgr's rows. `definition` finds a definition by its id (the catalogue);
/// `now` (unix seconds) bounds the history kept for the limits.
pub fn plan(backup: &Backup, definition: impl Fn(&str) -> Option<Arc<Summary>>, now: i64) -> Plan {
    planned(backup, &definition, now)
}

/// [`plan`]'s work, compiled once: each caller's lookup is its own closure type, and a generic
/// body would be one copy of the planner per caller.
fn planned(backup: &Backup, definition: &dyn Fn(&str) -> Option<Arc<Summary>>, now: i64) -> Plan {
    let mut out = Plan::default();
    let mut note = |subject: String, outcome: Outcome, why: String| out.notes.push(Note { subject, outcome, why });
    let (mut settings, mut tags, mut profiles, mut indexers, mut apps) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());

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
                        note(
                            "config.xml BindAddress".into(),
                            Outcome::Changed,
                            format!(
                                "Prowlarr listened on every address (*); dredgr listens on {listen}, every IPv4 address (give [::]:{p} for IPv6 too)"
                            ),
                        );
                    }
                }
                Err(why) => note("config.xml Port".into(), Outcome::NotImported, why),
            }
        }
        _ => note(
            "config.xml BindAddress, Port".into(),
            Outcome::NotImported,
            format!("{bind:?} and {port_text:?} are not an address and port"),
        ),
    }
    if let Some(base) = xml("UrlBase").filter(|b| !b.is_empty()) {
        match values.set(Name::UrlBase, base) {
            Ok(()) => settings.push((Name::UrlBase, values.text(Name::UrlBase))),
            Err(why) => note("config.xml UrlBase".into(), Outcome::NotImported, why),
        }
    }
    // Prowlarr writes `debug` at its first start (observed in the rig's backup, which never set
    // it): that says nothing of the user's wish, and dredgr's `debug` logs every request, so it
    // stays at dredgr's default. `trace` (turned up) is dredgr's `debug`, its most.
    match xml("LogLevel").filter(|l| !l.is_empty()) {
        Some(level) if level.eq_ignore_ascii_case("debug") => note(
            "config.xml LogLevel".into(),
            Outcome::Changed,
            format!(
                "Prowlarr's own default, debug; dredgr logs at its default, {} (set logLevel to debug for every request and query)",
                values.text(Name::LogLevel)
            ),
        ),
        Some(level) => match values.set(Name::LogLevel, level) {
            Ok(()) => {
                settings.push((Name::LogLevel, values.text(Name::LogLevel)));
                if level.eq_ignore_ascii_case("trace") {
                    note("config.xml LogLevel".into(), Outcome::Changed, "trace: dredgr's debug, its most".into());
                }
            }
            Err(why) => note("config.xml LogLevel".into(), Outcome::NotImported, why),
        },
        None => {}
    }
    let method = match xml("AuthenticationMethod").filter(|m| !m.is_empty()) {
        Some(m) if m.eq_ignore_ascii_case("basic") => {
            note(
                "config.xml AuthenticationMethod".into(),
                Outcome::Changed,
                "Basic, which Prowlarr no longer supports: dredgr's sign-in page (forms) instead".into(),
            );
            Some("forms".to_string())
        }
        Some(m) => Some(lower_first(m)),
        None => xml("AuthenticationEnabled").filter(|e| e.eq_ignore_ascii_case("true")).map(|_| {
            note(
                "config.xml AuthenticationEnabled".into(),
                Outcome::Changed,
                "an older Prowlarr's sign-in (Basic): dredgr's sign-in page (forms) instead".into(),
            );
            "forms".to_string()
        }),
    };
    if let Some(method) = method {
        match values.set(Name::AuthenticationMethod, &method) {
            Ok(()) => settings.push((Name::AuthenticationMethod, values.text(Name::AuthenticationMethod))),
            Err(why) => note("config.xml AuthenticationMethod".into(), Outcome::NotImported, why),
        }
    }
    if let Some(required) = xml("AuthenticationRequired").filter(|r| !r.is_empty()) {
        match values.set(Name::AuthenticationRequired, &lower_first(required)) {
            Ok(()) => settings.push((Name::AuthenticationRequired, values.text(Name::AuthenticationRequired))),
            Err(why) => note("config.xml AuthenticationRequired".into(), Outcome::NotImported, why),
        }
    }
    let hosts: Vec<&str> = xml("AllowedHosts")
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|h| !h.is_empty() && h.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_err())
        .collect();
    if !hosts.is_empty() {
        match values.set(Name::AllowedHosts, &hosts.join(",")) {
            Ok(()) => settings.push((Name::AllowedHosts, values.text(Name::AllowedHosts))),
            Err(why) => note("config.xml AllowedHosts".into(), Outcome::NotImported, why),
        }
    }
    let user = match &backup.user {
        Some(u) => match (&u.salt, u.iterations) {
            (Some(salt), Some(iterations)) => match crate::auth::User::from_rows(
                u.username.clone(),
                &format!("pbkdf2-sha512${iterations}${salt}${}", u.password),
            ) {
                Ok(user) => Some(user),
                Err(why) => {
                    note(
                        "table Users".into(),
                        Outcome::NotImported,
                        format!("{why}: set a login in the web interface (or `PUT /dredgr/v1/auth` with the API key)"),
                    );
                    None
                }
            },
            _ => {
                note("table Users".into(), Outcome::NotImported, "an older Prowlarr's unsalted password hash, which dredgr does not take: set a login in the web interface (or `PUT /dredgr/v1/auth` with the API key); until then the API key opens it".into());
                None
            }
        },
        None => None,
    };
    let ssl = xml("EnableSsl").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    for (key, value) in &backup.config_xml {
        let Some((_, use_, why)) = CONFIG_XML.iter().find(|(k, _, _)| k == key) else {
            note(format!("config.xml {key}"), Outcome::NotImported, "a setting this importer does not know".into());
            continue;
        };
        let shown = match key.as_str() {
            "EnableSsl" => ssl,
            "SslPort" | "SslCertPath" | "SslCertPassword" => false,
            _ => !value.trim().is_empty(),
        };
        if *use_ == TableUse::Reported && shown {
            let why = match xml("SslPort").and_then(|p| p.trim().parse::<u16>().ok()) {
                Some(port) if key == "EnableSsl" => format!("Prowlarr served HTTPS itself (port {port}); {why}"),
                _ if key == "EnableSsl" => format!("Prowlarr served HTTPS itself; {why}"),
                _ => (*why).to_string(),
            };
            note(format!("config.xml {key}"), Outcome::NotImported, why);
        }
    }

    let config = |k: &str| backup.config.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    if let Some(v) = config("certificatevalidation") {
        let word = lower_first(v);
        match values.set(Name::CertificateValidation, &word) {
            Ok(()) => settings.push((Name::CertificateValidation, word)),
            Err(why) => note("certificate validation".into(), Outcome::NotImported, why),
        }
    }
    // How long Prowlarr keeps its history: in the table only once changed from
    // its default, 30 days, which is dredgr's; 0 keeps everything in both.
    if let Some(v) = config("historycleanupdays") {
        match values.set(Name::HistoryDays, v) {
            Ok(()) => settings.push((Name::HistoryDays, values.text(Name::HistoryDays))),
            Err(why) => note(
                "history cleanup days".into(),
                Outcome::NotImported,
                format!("{why}; dredgr keeps {} days", values.text(Name::HistoryDays)),
            ),
        }
    }
    // Scheduled backups: the interval and the retention, in the table only once changed
    // from Prowlarr's 7 and 28 days, dredgr's defaults too. Prowlarr's folder is one on its side
    // (relative: to its data folder), so dredgr keeps its own.
    for (key, name, subject) in [
        ("backupinterval", Name::BackupIntervalDays, "backup interval"),
        ("backupretention", Name::BackupRetentionDays, "backup retention"),
    ] {
        if let Some(v) = config(key) {
            match values.set(name, v) {
                Ok(()) => settings.push((name, values.text(name))),
                Err(why) => note(
                    subject.into(),
                    Outcome::NotImported,
                    format!("{why}; dredgr keeps {} days", values.text(name)),
                ),
            }
        }
    }
    if let Some(v) = config("backupfolder").filter(|v| !v.is_empty()) {
        note(
            "backup folder".into(),
            Outcome::NotImported,
            format!(
                "\"{v}\" is Prowlarr's folder, its backups stay there; dredgr writes its own to backups/ in its data directory unless backupFolder says otherwise"
            ),
        );
    }
    let prowlarr_link_key = match config("downloadprotectionkey") {
        Some(k) if crate::links::ProwlarrLinks::new(k).is_some() => Some(k.to_string()),
        Some(_) => {
            note("download protection key".into(), Outcome::NotImported, "not a key Prowlarr makes (32 characters): the download links the apps still hold from Prowlarr answer 404".into());
            None
        }
        None => None,
    };
    let global_proxy = config("proxyenabled").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let bypass: Vec<String> = config("proxybypassfilter")
        .unwrap_or("")
        .split([',', ';'])
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let mut global_imported = false;
    if global_proxy {
        let subject = "the global proxy".to_string();
        match global_of(&backup.config, &bypass).and_then(|text| values.set(Name::GlobalProxy, &text)) {
            Ok(()) => {
                settings.push((Name::GlobalProxy, values.text(Name::GlobalProxy)));
                global_imported = true;
            }
            Err(why) => note(
                subject,
                Outcome::NotImported,
                format!("{why}; the indexers Prowlarr reached through it are imported switched off"),
            ),
        }
    }

    for (id, label) in &backup.tags {
        match crate::store::tags::label(label) {
            Ok(l) if tags.iter().any(|(_, t): &(u32, String)| *t == l) => note(
                format!("tag {id} ({label})"),
                Outcome::NotImported,
                "another tag has its label (letter case aside)".into(),
            ),
            Ok(l) => tags.push((*id, l)),
            Err(why) => note(format!("tag {id} ({label})"), Outcome::NotImported, why.to_string()),
        }
    }
    let tag_ids: Vec<u32> = tags.iter().map(|(id, _)| *id).collect();
    let known_tags = |given: &[u32]| -> Vec<u32> { given.iter().copied().filter(|t| tag_ids.contains(t)).collect() };

    for p in &backup.sync_profiles {
        let Ok(minimum_seeders) = u32::try_from(p.minimum_seeders) else {
            note(
                format!("sync profile {} ({})", p.id, p.name),
                Outcome::NotImported,
                format!("minimum seeders {} is not a count", p.minimum_seeders),
            );
            continue;
        };
        let name = p.name.trim();
        if name.is_empty() || profiles.iter().any(|q: &SyncProfile| q.name.to_lowercase() == name.to_lowercase()) {
            note(
                format!("sync profile {} ({})", p.id, p.name),
                Outcome::NotImported,
                "its name is empty or another profile's".into(),
            );
            continue;
        }
        profiles.push(SyncProfile {
            id: p.id,
            name: name.to_string(),
            profile: crate::sync::Profile {
                rss: p.enable_rss,
                automatic: p.enable_automatic_search,
                interactive: p.enable_interactive_search,
                minimum_seeders,
            },
            indexers: Vec::new(),
        });
    }

    let mut proxies: Vec<crate::proxy::Configured> = Vec::new();
    let mut carriers_not_imported: Vec<u32> = Vec::new();
    for p in &backup.proxies {
        let subject = format!("proxy {} ({})", p.id, p.name);
        let carrier = p.implementation != SOLVER;
        let after = if carrier {
            "; the indexers Prowlarr reached through it are imported switched off"
        } else {
            "; the indexers it served are imported and reach their sites without one"
        };
        let mut changes = Vec::new();
        let made = proxy_input(p, &known_tags, &mut changes).and_then(|input| {
            if proxies.iter().any(|o| o.name.to_lowercase() == input.name.trim().to_lowercase()) {
                return Err("another proxy has its name (letter case aside)".to_string());
            }
            crate::native::proxies::configure(input, None).map_err(|p| p.detail.trim_end_matches('.').to_string())
        });
        match made {
            Ok(mut c) => {
                c.id = p.id;
                if c.tags.len() < p.tags.len() {
                    changes.push("it held a tag that is not imported".into());
                }
                for why in changes {
                    note(subject.clone(), Outcome::Changed, why);
                }
                proxies.push(c);
            }
            Err(why) => {
                note(subject, Outcome::NotImported, format!("{why}{after}"));
                if carrier {
                    carriers_not_imported.push(p.id);
                }
            }
        }
    }
    let carriage = crate::proxy::Proxies::new(proxies.clone());

    let profile_ids: Vec<u32> = profiles.iter().map(|p| p.id).collect();
    for ix in &backup.indexers {
        let subject = format!("indexer {} ({})", ix.id, ix.name);
        let mut changes = Vec::new();
        let summary = if ix.implementation == CARDIGANN {
            let id = definition_file(ix);
            match definition(id) {
                Some(s) => Some(s),
                None => {
                    note(
                        subject,
                        Outcome::NotImported,
                        format!("Prowlarr's definition {id:?} is not among dredgr's definitions"),
                    );
                    continue;
                }
            }
        } else {
            None
        };
        // Prowlarr's implementation is the tracker's name.
        let native = dredgr_native::TRACKERS.iter().copied().find(|t| t.implementation == ix.implementation);
        let kind = match ix.implementation.as_str() {
            CARDIGANN => IndexerKind::Definition,
            "Torznab" => IndexerKind::Torznab,
            "Newznab" => IndexerKind::Newznab,
            _ if native.is_some() => IndexerKind::Native,
            other => {
                let why = match RETIRED.iter().find(|(i, _)| *i == other) {
                    Some((_, Some(definition))) => format!(
                        "Prowlarr no longer offers its own code for it ({other}, marked obsolete): the definition {definition} took its place; add that instead"
                    ),
                    Some((_, None)) => format!(
                        "Prowlarr no longer offers it ({other}, marked obsolete) and no definition took its place"
                    ),
                    None => format!("Prowlarr runs it with its own code ({other}); dredgr has none for it yet"),
                };
                note(subject, Outcome::NotImported, why);
                continue;
            }
        };
        let mut input = indexer_input(ix, kind, summary.as_deref(), native, &mut changes);
        input.tags = Some(known_tags(&ix.tags));
        if !profile_ids.contains(&ix.app_profile_id) {
            changes.push(format!("its sync profile {} is not imported: it has the default", ix.app_profile_id));
            input.sync_profile_id = Some(DEFAULT_PROFILE);
        }
        if ix.enable {
            // The proxy Prowlarr sent its requests through: of those sharing a tag, the one of
            // lowest id (FlareSolverr only solves challenges); none: the global proxy, unless
            // its bypass list names the host (local addresses not assumed bypassed).
            let prowlarrs = backup
                .proxies
                .iter()
                .filter(|p| p.implementation != SOLVER && p.tags.iter().any(|t| ix.tags.contains(t)))
                .min_by_key(|p| p.id);
            let through = match prowlarrs {
                Some(p) if !carriage.carries(p.id, ix.id, input.tags.as_deref().unwrap_or(&[])) => Some(format!(
                    "the proxy {}, which {}",
                    p.name,
                    if carriers_not_imported.contains(&p.id) {
                        "is not imported"
                    } else {
                        "does not carry it in dredgr (a tag not imported)"
                    }
                )),
                Some(_) => None,
                None => (global_proxy
                    && !global_imported
                    && !bypassed(
                        host_of(
                            input
                                .base_url
                                .as_deref()
                                .or(summary.as_ref().and_then(|s| s.links.first().map(String::as_str)))
                                .or(native.and_then(|t| t.links.first().copied()))
                                .unwrap_or(""),
                        ),
                        &bypass,
                    ))
                .then(|| "the global proxy, which is not imported".to_string()),
            };
            if let Some(through) = through {
                input.enable = Some(false);
                changes.push(format!("Prowlarr reached it through {through}; switched off so it does not reach the site from this machine's own address"));
            }
        }
        if ix.download_client_id != 0 {
            changes.push(format!(
                "Prowlarr sent its grabs to download client {}; dredgr answers the apps' grabs only",
                ix.download_client_id
            ));
        }
        let taken = |n: &str| indexers.iter().any(|c: &IndexerConfig| c.name.trim().to_lowercase() == n.to_lowercase());
        match crate::native::indexers::configure(&input, None, summary.as_deref(), &taken, false) {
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

    let default_dredgr_url = format!("http://localhost:{}{}", values.listen.port(), values.url_base);
    for a in &backup.apps {
        let subject = format!("app {} ({})", a.id, a.name);
        let kind = match a.implementation.as_str() {
            "Sonarr" => AppKind::Sonarr,
            "Radarr" => AppKind::Radarr,
            "Lidarr" => AppKind::Lidarr,
            "Whisparr" => AppKind::Whisparr,
            other => {
                note(
                    subject,
                    Outcome::NotImported,
                    format!("dredgr syncs Sonarr, Radarr, Lidarr and Whisparr, not {other}"),
                );
                continue;
            }
        };
        let s = &a.settings;
        let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
        let cats = |k: &str| {
            s.get(k)
                .and_then(Value::as_array)
                .map(|v| v.iter().filter_map(|c| c.as_u64().and_then(|c| u32::try_from(c).ok())).collect::<Vec<u32>>())
        };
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
        match crate::native::apps::configure(input, None, &|| default_dredgr_url.clone()) {
            Ok(mut app) => {
                app.id = a.id;
                apps.push(app);
            }
            Err(p) => note(subject, Outcome::NotImported, p.detail),
        }
    }

    let key = key_digest(api_key.as_deref().unwrap_or(""));
    for app in &apps {
        let mut entries = Vec::new();
        for m in backup.mappings.iter().filter(|m| m.app_id == app.id) {
            if indexers.iter().any(|i| i.id == m.indexer_id) {
                entries.push(Entry { entry: u64::from(m.remote_indexer_id), indexer: m.indexer_id, key });
            } else if app.level != crate::sync::Level::Disabled {
                let name = backup.indexers.iter().find(|i| i.id == m.indexer_id).map_or("?", |i| i.name.as_str());
                note(
                    format!("indexer {} ({name})", m.indexer_id),
                    Outcome::NotImported,
                    format!(
                        "its entry {} in {} is deleted at dredgr's first sync of that app",
                        m.remote_indexer_id, app.name
                    ),
                );
            }
        }
        entries.sort_by_key(|e| e.entry);
        out.entries.push((app.id, entries));
    }

    // The last day's queries and grabs of imported indexers (History's kinds as recorded: 1 a
    // grab, 2 a query, 3 an app's query without terms; the others count nothing).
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

    // The sessions of imported definition indexers that Prowlarr did not count expired,
    // and of native trackers whose session is cookies too (GreatPosterWall's, Secret Cinema's,
    // DICMusic's, BrokenStones'); one without a date is taken (the site turns it away if it
    // ended, then dredgr logs in).
    for s in &backup.sessions {
        if s.expires.is_none_or(|e| e > now)
            && indexers.iter().any(|i| {
                i.id == s.indexer_id
                    && (i.definition.is_some() || i.native.as_deref().is_some_and(dredgr_native::session_is_cookies))
            })
        {
            out.sessions.push((s.indexer_id, s.cookies.clone()));
        }
    }
    // A native tracker's from its stored settings: AvistaZ's family keeps its last
    // login's token there, without a date (the site turns an ended one away, then dredgr logs
    // in, as Prowlarr does).
    for ix in &backup.indexers {
        if let Some((_, Some(session))) = dredgr_native::stored_session(&ix.implementation, &ix.settings)
            && indexers.iter().any(|i| i.id == ix.id && i.native.is_some())
        {
            out.sessions.push((ix.id, session));
        }
    }

    let mut webhooks: Vec<crate::store::webhooks::Webhook> = Vec::new();
    for n in &backup.notifications {
        let subject = format!("notification {} ({})", n.id, n.name);
        if n.implementation != "Webhook" {
            note(
                subject,
                Outcome::NotImported,
                format!(
                    "a {} notification: dredgr sends its health and grab events to webhooks only (`/webhooks`)",
                    n.implementation
                ),
            );
            continue;
        }
        use crate::native::webhooks::{WebhookInput, WebhookMethod};
        let text = |k: &str| n.settings.get(k).and_then(Value::as_str).map(str::to_string);
        // Prowlarr's `WebhookMethod`: 1 POST (its default when left out), 2 PUT.
        let method = match n.settings.get("method").filter(|v| !v.is_null()) {
            None => WebhookMethod::Post,
            Some(v) if v.as_i64() == Some(1) => WebhookMethod::Post,
            Some(v) if v.as_i64() == Some(2) => WebhookMethod::Put,
            Some(v) => {
                note(subject, Outcome::NotImported, format!("method {v} is neither 1 (POST) nor 2 (PUT)"));
                continue;
            }
        };
        if webhooks.iter().any(|w| w.name.to_lowercase() == n.name.trim().to_lowercase()) {
            note(subject, Outcome::NotImported, "another webhook has its name (letter case aside)".into());
            continue;
        }
        let input = WebhookInput {
            name: n.name.clone(),
            url: text("url").unwrap_or_default(),
            method: Some(method),
            username: text("username"),
            password: text("password"),
            on_health_issue: Some(n.on_health_issue),
            on_health_restored: Some(n.on_health_restored),
            include_health_warnings: Some(n.include_health_warnings),
            on_grab: Some(n.on_grab),
            tags: Some(known_tags(&n.tags)),
        };
        match crate::native::webhooks::configure(input, None) {
            Ok(mut w) => {
                w.id = n.id;
                if n.on_application_update {
                    let idle = if w.on_health_issue || w.on_health_restored || w.on_grab {
                        ""
                    } else {
                        "; it wants no other event, so it sends nothing until onHealthIssue, onHealthRestored or onGrab is set (`/webhooks`)"
                    };
                    note(
                        subject.clone(),
                        Outcome::Changed,
                        format!("its application update events are not sent: dredgr does not update itself{idle}"),
                    );
                }
                if w.tags.len() < n.tags.len() {
                    let all =
                        if w.tags.is_empty() && w.on_grab { ": it is sent the grabs of every indexer" } else { "" };
                    note(subject, Outcome::Changed, format!("it held a tag that is not imported{all}"));
                }
                webhooks.push(w);
            }
            Err(p) => note(subject, Outcome::NotImported, p.detail.trim_end_matches('.').to_string()),
        }
    }
    // A Prowlarr whose table lacks the columns read (`import::read_db`) reads no row.
    if let Some((_, rows)) = backup
        .tables
        .iter()
        .find(|(t, rows)| t == "Notifications" && *rows > 0)
        .filter(|_| backup.notifications.is_empty())
    {
        note(
            "table Notifications".into(),
            Outcome::NotImported,
            format!(
                "rows: {rows}; not read: its columns are not those of Prowlarr 2.7.0; add the webhooks through `/webhooks`"
            ),
        );
    }

    for (table, rows) in &backup.tables {
        match TABLES.iter().find(|(t, _, _)| t == table) {
            Some((_, TableUse::Reported, why)) if *rows > 0 => {
                note(format!("table {table}"), Outcome::NotImported, format!("rows: {rows}; {why}"))
            }
            Some(_) => {}
            None => note(
                format!("table {table}"),
                Outcome::NotImported,
                format!("rows: {rows}; a table this importer does not know"),
            ),
        }
    }

    out.api_key = api_key;
    out.user = user;
    out.prowlarr_link_key = prowlarr_link_key;
    out.proxies = proxies;
    out.webhooks = webhooks;
    out.settings = settings;
    out.tags = tags;
    out.profiles = profiles;
    out.indexers = indexers;
    out.apps = apps;
    out
}

/// The global proxy of Prowlarr's Config table as the `globalProxy` setting's text, or why not.
/// `bypass`: its bypass list, split.
fn global_of(table: &[(String, String)], bypass: &[String]) -> Result<String, String> {
    use crate::proxy::{Global, Kind, Proxy};
    let config = |k: &str| table.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    let kind = match config("proxytype").unwrap_or("").to_ascii_lowercase().as_str() {
        "http" => Kind::Http,
        "socks4" => Kind::Socks4,
        "socks5" => Kind::Socks5,
        other => return Err(format!("its type {other:?} is not one dredgr speaks")),
    };
    let port_text = config("proxyport").unwrap_or("");
    let port = port_text.parse::<u16>().map_err(|_| format!("its port {port_text:?} is not a port"))?;
    let text = |k: &str| config(k).unwrap_or("").to_string();
    let host = crate::native::proxies::bare_host(config("proxyhostname").unwrap_or("")).to_string();
    let bypass_local = config("proxybypasslocaladdresses").is_none_or(|v| !v.eq_ignore_ascii_case("false"));
    let g = Global {
        proxy: std::sync::Arc::new(Proxy {
            kind,
            host,
            port,
            username: text("proxyusername"),
            password: text("proxypassword"),
        }),
        bypass: bypass.to_vec(),
        bypass_local,
    };
    g.check()?;
    Ok(g.text())
}

/// A row of `IndexerProxies` as the API's input, or why not.
fn proxy_input(
    p: &super::Proxy,
    known_tags: &dyn Fn(&[u32]) -> Vec<u32>,
    changes: &mut Vec<String>,
) -> Result<crate::native::proxies::ProxyInput, String> {
    use crate::native::proxies::ProxyOrSolverKind as K;
    let s = &p.settings;
    let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
    let number = |k: &str| s.get(k).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())));
    let kind = match p.implementation.as_str() {
        "Http" => K::Http,
        "Socks4" => K::Socks4,
        "Socks5" => K::Socks5,
        SOLVER => K::Flaresolverr,
        other => return Err(format!("{other}: a kind of proxy this importer does not know")),
    };
    let mut input = crate::native::proxies::ProxyInput {
        name: p.name.clone(),
        kind,
        host: None,
        port: None,
        url: None,
        timeout_seconds: None,
        username: None,
        password: None,
        tags: Some(known_tags(&p.tags)),
    };
    if kind == K::Flaresolverr {
        input.url = text("host");
        input.timeout_seconds = match number("requestTimeout") {
            None => None,
            Some(t) => Some(
                u32::try_from(t)
                    .map_err(|_| format!("its request timeout {t} s is not one dredgr takes (1 to 600 s)"))?,
            ),
        };
    } else {
        input.host = text("host");
        input.port = match number("port") {
            None => None,
            Some(n) => Some(u16::try_from(n).map_err(|_| format!("its port {n} is not a port"))?),
        };
        input.username = text("username").filter(|u| !u.is_empty());
        let password = text("password").unwrap_or_default();
        if kind == K::Socks4 && !password.is_empty() {
            changes.push("its password is left out: SOCKS4 has none (only the user name, sent as the user id)".into());
            input.password = Some(String::new());
        } else {
            input.password = Some(password);
        }
    }
    Ok(input)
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
    bypass.iter().any(|p| crate::proxy::wildcard(p, &host))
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
fn indexer_input(
    ix: &super::Indexer,
    kind: IndexerKind,
    summary: Option<&Summary>,
    native: Option<&dredgr_native::Spec>,
    changes: &mut Vec<String>,
) -> IndexerInput {
    let s = &ix.settings;
    let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
    let base = s.get("baseSettings");
    let limit = |k: &str, changes: &mut Vec<String>| count(base.and_then(|b| b.get(k)), k, changes);
    let query_limit = limit("queryLimit", changes);
    let grab_limit = limit("grabLimit", changes);
    let request_timeout_seconds = limit("queryTimeout", changes).map(u64::from).filter(|s| {
        let ok = crate::native::indexers::REQUEST_TIMEOUT_S.contains(s);
        if !ok {
            changes.push(format!("queryTimeout {s} is not 1 to 86400 seconds: left unset"));
        }
        ok
    });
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
        request_timeout_seconds,
        tags: None,
        sync_profile_id: Some(ix.app_profile_id),
        enable: Some(ix.enable),
        priority: Some(u32::try_from(ix.priority).unwrap_or(0)),
        torrent,
        query_limit,
        grab_limit,
        limits_unit,
        // Kept only where it differs from the kind's default (an API-made indexer leaves it
        // unset); a Usenet indexer cannot have it off.
        redirect: (ix.redirect != usenet && !usenet).then_some(ix.redirect),
        vip_expiration: vip_expiration(s.get("vipExpiration"), changes),
    };
    match (summary, native) {
        (Some(def), _) => {
            input.definition = Some(def.id.clone());
            input.settings = Some(definition_settings(s.get("extraFieldData"), def, changes));
        }
        (None, Some(spec)) => {
            input.definition = Some(spec.id.to_string());
            input.settings = Some(native_settings(s, spec, changes));
        }
        (None, None) => {
            input.generic = Some(GenericInput {
                api_path: text("apiPath").filter(|p| !p.is_empty()),
                api_key: text("apiKey").filter(|k| !k.is_empty()),
                additional_parameters: text("additionalParameters").filter(|a| !a.is_empty()),
            });
        }
    }
    input
}

/// Prowlarr's `vipExpiration` (Generic Newznab and Torznab), a text it stores as written and its
/// checks read with .NET's lenient date parser (golden `vip/vip.json`): a date
/// `YYYY-MM-DD`, spaces around it trimmed, is taken; anything else (a time of day, another
/// order of day and month, words) is dropped and reported, to be set again as a date.
pub(crate) fn vip_expiration(v: Option<&Value>, changes: &mut Vec<String>) -> Option<String> {
    let text = v.and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())?;
    if crate::config::vip_day(text).is_some() {
        return Some(text.to_string());
    }
    changes.push(format!(
        "vipExpiration {text:?} is not a date written YYYY-MM-DD: dropped; set the day the VIP expires again"
    ));
    None
}

/// A native tracker's settings from Prowlarr's stored settings, which keeps them by the
/// names its API's schema shows, the names dredgr's tracker takes
/// (`compare_native::tests::native_settings_are_prowlarrs_fields`): text as written, a checkbox
/// `true`/`false`, a multi-select's list of options joined by commas. What is null or missing is
/// left out (a required one then refuses the indexer, named); what dredgr's tracker does not take
/// is dropped and reported, except Prowlarr's own
/// fields every indexer has (`baseUrl`, `baseSettings`, `torrentBaseSettings`), the VIP
/// expiry and the login session (AvistaZ's `token`), read elsewhere.
fn native_settings(stored: &Value, spec: &dredgr_native::Spec, changes: &mut Vec<String>) -> Vec<SettingInput> {
    use dredgr_native::SettingKind;
    let mut out = Vec::new();
    // The setting Prowlarr keeps the tracker's login session in is the session's.
    let session = dredgr_native::stored_session(spec.implementation, stored).map(|(name, _)| name);
    let Some(stored) = stored.as_object() else { return out };
    for (name, v) in stored {
        let Some(setting) = spec.settings.iter().find(|s| s.name == name) else {
            if !matches!(name.as_str(), "baseUrl" | "baseSettings" | "torrentBaseSettings" | "vipExpiration")
                && session != Some(name.as_str())
                && !v.is_null()
                && v != ""
            {
                changes.push(format!("setting {name:?}: dredgr's {} has no such setting: dropped", spec.name));
            }
            continue;
        };
        let value = match (setting.kind, v) {
            (_, Value::Null) => None,
            (SettingKind::Checkbox, Value::Bool(b)) => Some(b.to_string()),
            (SettingKind::Text | SettingKind::Password, Value::String(t)) => Some(t.clone()),
            (SettingKind::Text | SettingKind::Password, Value::Number(n)) => Some(n.to_string()),
            // A number as Prowlarr stores it (Torrent RSS Feed's default size in MB).
            (SettingKind::Number, Value::Number(n)) => Some(n.to_string()),
            // A multi-select's values as Prowlarr stores them, a list of numbers (HDBits'
            // codecs, observed `native/hdbits.json` `filters`): joined by commas, when each is
            // one of the options.
            (SettingKind::MultiSelect(options), Value::Array(list)) => {
                let values: Option<Vec<String>> = list
                    .iter()
                    .map(|x| {
                        x.as_u64()
                            .map(|n| n.to_string())
                            .or_else(|| x.as_str().map(str::to_string))
                            .filter(|x| options.iter().any(|(o, _)| o == x))
                    })
                    .collect();
                match values {
                    Some(values) => Some(values.join(",")),
                    None => {
                        changes.push(format!("setting {name:?}: {v} is not among its options: left unset"));
                        None
                    }
                }
            }
            // A select's value as Prowlarr stores it, a number (IPTorrents' sort order), when
            // it is one of the options.
            (SettingKind::Select(options), Value::Number(n)) if options.iter().any(|(o, _)| *o == n.to_string()) => {
                Some(n.to_string())
            }
            (_, other) => {
                let shown = if setting.secret() { "a value".to_string() } else { other.to_string() };
                changes.push(format!("setting {name:?}: {shown} is not what it takes: left unset"));
                None
            }
        };
        if let Some(value) = value {
            out.push(SettingInput { name: name.clone(), value: Some(value) });
        }
    }
    out
}

/// A definition indexer's settings from Prowlarr's `extraFieldData`, by the definition's
/// declarations: a checkbox's `true`/`false`, a select's option by its place in Prowlarr's order
/// ([`prowlarr_order`]), text as written. What is null or missing takes the definition's default.
fn definition_settings(extra: Option<&Value>, def: &Summary, changes: &mut Vec<String>) -> Vec<SettingInput> {
    let mut out = Vec::new();
    let Some(extra) = extra.and_then(Value::as_object) else { return out };
    for (name, v) in extra {
        let Some(d) = def.settings.iter().find(|d| &d.name == name) else {
            // `CAPTCHA`: the answer Prowlarr's add or edit form sent with its test
            // (`cardigannCaptcha`), good for that one login only; dredgr shows its own captcha.
            if !name.starts_with("info") && name != "CAPTCHA" && !v.is_null() && v != "" {
                changes.push(format!("setting {name:?}: the definition has no such setting now: dropped"));
            }
            continue;
        };
        if d.kind.starts_with("info") || v.is_null() {
            continue;
        }
        let dropped = |why: String, changes: &mut Vec<String>| {
            changes.push(format!("setting {name:?}: {why}: the definition's default is used"))
        };
        let value = match (d.kind.as_str(), v) {
            ("checkbox", Value::Bool(b)) => Some(b.to_string()),
            ("select", Value::Number(n)) => match (prowlarr_order(&d.options), n.as_u64()) {
                (None, _) => {
                    dropped("Prowlarr keeps the option's place in its own order, which dredgr cannot work out for these option keys".into(), changes);
                    None
                }
                // Not `i as usize`: 2^32 + 1 was option 1 on a 32-bit system.
                (Some(order), Some(i)) if usize::try_from(i).is_ok_and(|i| i < order.len()) => {
                    Some(d.options[order[i as usize]].0.clone())
                }
                _ => {
                    dropped(format!("option {n} is not one of the definition's {}", d.options.len()), changes);
                    None
                }
            },
            ("select", Value::String(k)) if d.options.iter().any(|(o, _)| o == k) => Some(k.clone()),
            ("multi-select", _) => {
                dropped(
                    "a multi-select's form in Prowlarr's backup was never recorded (no upstream definition has one)"
                        .into(),
                    changes,
                );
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
    use crate::import::{
        App as PApp, Event, Indexer as PIndexer, Mapping, Session as PSession, SyncProfile as PProfile,
    };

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
        assert_eq!(
            prowlarr_order(&opts(&["B", "a", "A", "ab"])),
            Some(vec![1, 2, 3, 0]),
            "case ignored first, then lower before upper; a prefix first"
        );
        assert_eq!(prowlarr_order(&opts(&["9", "10"])), Some(vec![1, 0]));
        assert_eq!(prowlarr_order(&opts(&["a", "é"])), None, "not modelled: not guessed");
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
        let s = |name: &str, kind: &str, default: Option<&str>, options: &[&str]| dredgr_engine::definition::Setting {
            name: name.into(),
            kind: kind.into(),
            label: None,
            default: default.map(Into::into),
            options: opts(options),
            defaults: Vec::new(),
        };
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
            verification: crate::coverage::Verification {
                level: 0,
                compared_with: None,
                declared: Vec::new(),
                stopped_by: None,
            },
        })
    }

    fn indexer(id: u32, name: &str, implementation: &str, settings: Value) -> PIndexer {
        PIndexer {
            id,
            name: name.into(),
            implementation: implementation.into(),
            config_contract: String::new(),
            settings,
            enable: true,
            priority: 25,
            app_profile_id: 1,
            tags: Vec::new(),
            redirect: implementation == "Newznab",
            download_client_id: 0,
            added: None,
        }
    }

    fn backup() -> Backup {
        Backup {
            version: "v2.7.0.5723".into(),
            config_xml: vec![
                ("ApiKey".into(), "prowlarrkey".into()),
                ("Port".into(), "9797".into()),
                ("BindAddress".into(), "192.168.1.5".into()),
                ("UrlBase".into(), String::new()),
            ],
            sync_profiles: vec![PProfile {
                id: 1,
                name: "Standard".into(),
                enable_rss: true,
                enable_interactive_search: true,
                enable_automatic_search: true,
                minimum_seeders: 1,
            }],
            tags: vec![(1, "tv".into()), (2, "not a label".into()), (3, "TV".into())],
            indexers: vec![
                indexer(
                    1,
                    "Site",
                    "Cardigann",
                    json!({"definitionFile": "site", "extraFieldData": {"username": "me", "freeleech": true, "sort": 0, "order": 5, "info_x": "text", "gone": "x", "CAPTCHA": "ACC7Q"}, "baseSettings": {"limitsUnit": 1, "grabLimit": 3, "queryTimeout": 30}}),
                ),
                indexer(2, "Gone", "Cardigann", json!({"definitionFile": "nowhere"})),
                indexer(3, "Native", "FileList", json!({})),
                indexer(
                    4,
                    "Nzb",
                    "Newznab",
                    json!({"baseUrl": "https://nzb.example", "apiPath": "/api", "apiKey": "k", "additionalParameters": "", "vipExpiration": "2027-02-28"}),
                ),
                PIndexer { priority: 0, ..indexer(5, "Bad", "Torznab", json!({"baseUrl": "https://t.example"})) },
                PIndexer {
                    tags: vec![1, 2],
                    app_profile_id: 9,
                    ..indexer(
                        6,
                        "Feed",
                        "Torznab",
                        json!({"baseUrl": "https://feed.example", "apiKey": "", "vipExpiration": " 2027-02-28 ", "torrentBaseSettings": {"seedRatio": 2.5, "seedTime": -3, "preferMagnetUrl": true}, "baseSettings": {"queryTimeout": 0}}),
                    )
                },
            ],
            apps: vec![
                PApp {
                    id: 1,
                    name: "Sonarr".into(),
                    implementation: "Sonarr".into(),
                    config_contract: String::new(),
                    settings: json!({"prowlarrUrl": "http://dredgr:9797/", "baseUrl": "http://sonarr:8989", "apiKey": "sk", "syncCategories": [5000], "animeSyncCategories": [5070]}),
                    sync_level: 2,
                    tags: vec![],
                },
                PApp {
                    id: 2,
                    name: "Radarr".into(),
                    implementation: "Radarr".into(),
                    config_contract: String::new(),
                    settings: json!({"baseUrl": "http://radarr:7878", "apiKey": "rk", "animeSyncCategories": [1]}),
                    sync_level: 0,
                    tags: vec![1, 2],
                },
                PApp {
                    id: 3,
                    name: "Sonarr2".into(),
                    implementation: "Sonarr".into(),
                    config_contract: String::new(),
                    settings: json!({"baseUrl": "http://sonarr2:8989"}),
                    sync_level: 2,
                    tags: vec![],
                },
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

    /// A select's place past `u32` is not one of the options: 2^32 + 1 was option 1 on a 32-bit
    /// system.
    #[test]
    fn a_select_place_past_u32_is_dropped() {
        let def = summary();
        let b = Backup {
            indexers: vec![indexer(
                1,
                "Site",
                "Cardigann",
                json!({"definitionFile": "site", "extraFieldData": {"order": 4_294_967_297u64}}),
            )],
            ..Backup::default()
        };
        let p = plan(&b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let notes = notes_of(&p, "indexer 1 (Site)");
        assert!(notes.iter().any(|(_, w)| w.contains("\"order\"") && w.contains("option 4294967297")), "{notes:?}");
    }

    #[test]
    fn a_backup_planned() {
        let def = summary();
        let p = plan(&backup(), |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        assert_eq!(
            (p.api_key.as_deref(), p.settings.clone()),
            (Some("prowlarrkey"), vec![(Name::Listen, "192.168.1.5:9797".to_string())])
        );
        assert_eq!(p.tags, [(1, "tv".to_string())]);
        assert_eq!(notes_of(&p, "tag 2 (not a label)").len(), 1);
        assert_eq!(notes_of(&p, "tag 3 (TV)").len(), 1);

        let ix: Vec<u32> = p.indexers.iter().map(|i| i.id).collect();
        assert_eq!(ix, [1, 4, 6]);
        let site = &p.indexers[0];
        assert_eq!(
            site.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("freeleech".into(), "true".into()),
                ("sort".into(), "seeders".into())
            ],
            "select 0 is Prowlarr's first key, not the file's"
        );
        assert_eq!(
            (site.base_url.as_str(), site.options.grab_limit, site.options.limits_unit, site.request_timeout_s),
            ("https://site.example/", Some(3), crate::config::LimitsUnit::Hour, Some(30))
        );
        let site_notes = notes_of(&p, "indexer 1 (Site)");
        assert!(
            site_notes.iter().any(|(o, w)| *o == Outcome::Changed && w.contains("\"order\"") && w.contains("option 5")),
            "an index past the options keeps the default: {site_notes:?}"
        );
        assert!(
            site_notes.iter().any(|(_, w)| w.contains("\"gone\"")),
            "a setting the definition lost: {site_notes:?}"
        );
        assert!(!site_notes.iter().any(|(_, w)| w.contains("info_x")), "info texts are not carried");
        assert!(
            !site_notes.iter().any(|(_, w)| w.contains("CAPTCHA")),
            "the captcha's answer is no setting: {site_notes:?}"
        );
        assert!(notes_of(&p, "indexer 2 (Gone)")[0].1.contains("\"nowhere\""));
        assert_eq!(
            notes_of(&p, "indexer 5 (Bad)"),
            [(Outcome::NotImported, "priority: give 1 (the first choice) to 50.")]
        );
        let nzb = &p.indexers[1];
        assert_eq!(
            (
                nzb.options.redirect,
                nzb.options.redirect_on(true),
                nzb.newznab.as_ref().map(|g| (g.api_key.as_deref(), g.additional_parameters.as_deref()))
            ),
            (None, true, Some((Some("k"), None))),
            "Newznab: redirect is its default (on)"
        );
        assert_eq!(
            (nzb.options.vip_expiration.as_deref(), p.indexers[2].options.vip_expiration.as_deref()),
            (Some("2027-02-28"), Some("2027-02-28")),
            "spaces around the date trimmed"
        );
        let mut changes = Vec::new();
        assert_eq!(vip_expiration(Some(&json!("2027-02-28T10:00:00Z")), &mut changes), None);
        assert!(
            changes.len() == 1 && changes[0].starts_with("vipExpiration \"2027-02-28T10:00:00Z\" is not"),
            "a time of day dropped and reported: {changes:?}"
        );
        assert_eq!(
            (
                vip_expiration(Some(&json!("")), &mut changes),
                vip_expiration(Some(&Value::Null), &mut changes),
                changes.len()
            ),
            (None, None, 1),
            "none is no change"
        );
        let feed = &p.indexers[2];
        assert_eq!(
            (
                feed.tags.clone(),
                feed.sync_profile,
                feed.options.seed_ratio,
                feed.options.seed_time_minutes,
                feed.options.prefer_magnet_url
            ),
            (vec![1], DEFAULT_PROFILE, Some(2.5), None, true),
            "tags and profiles not imported left out"
        );
        assert_eq!(feed.torznab.as_ref().map(|g| g.api_key.clone()), Some(None));
        let feed_notes = notes_of(&p, "indexer 6 (Feed)");
        assert!(
            feed_notes.iter().any(|(_, w)| w.contains("sync profile 9"))
                && feed_notes.iter().any(|(_, w)| w.contains("seedTime -3"))
                && feed_notes.iter().any(|(_, w)| w.contains("queryTimeout 0")),
            "{feed_notes:?}"
        );
        assert_eq!(
            p.indexers.iter().find(|i| i.id == 6).expect("feed").request_timeout_s,
            None,
            "a timeout of 0 is left unset, the indexer kept"
        );

        assert_eq!(
            p.apps
                .iter()
                .map(|a| (a.id, a.dredgr_url.as_str(), a.anime_categories.clone(), a.tags.clone()))
                .collect::<Vec<_>>(),
            [(1, "http://dredgr:9797", vec![5070], vec![]), (2, "http://localhost:9797", vec![], vec![1])]
        );
        assert!(
            notes_of(&p, "app 3 (Sonarr2)")[0].1.starts_with("apiKey"),
            "an app without a key refused by the API's check"
        );
        assert_eq!(
            p.entries,
            [(1, vec![Entry { entry: 40, indexer: 1, key: key_digest("prowlarrkey") }]), (2, vec![])]
        );
        assert_eq!(notes_of(&p, "indexer 3 (Native)").len(), 2, "{:?}", p.notes);
        assert!(
            notes_of(&p, "indexer 3 (Native)")[1].1.contains("entry 41 in Sonarr"),
            "the entry in the full-sync app reported as going, the disabled app's not"
        );
        assert_eq!(
            p.uses,
            [(1, Use::Query, 98_000), (1, Use::Grab, 99_000)],
            "oldest first: not older than a day, not after now, not a kind that counts nothing"
        );
    }

    /// Prowlarr's Webhook notifications become webhooks with their ids, method,
    /// credentials, health and grab flags and tags (`WebhookSettings`: `url`, `method` 1 POST or
    /// 2 PUT, `username`, `password`); the events dredgr does not send and the tags not imported
    /// are reported, other kinds not imported.
    #[test]
    fn webhooks_imported_with_their_ids() {
        let n = |id: u32, name: &str, implementation: &str, settings: Value| crate::import::Notification {
            id,
            name: name.into(),
            implementation: implementation.into(),
            settings,
            on_health_issue: true,
            include_health_warnings: false,
            on_health_restored: true,
            on_grab: false,
            on_application_update: false,
            tags: Vec::new(),
        };
        let notifications = vec![
            crate::import::Notification {
                include_health_warnings: true,
                on_health_restored: false,
                on_grab: true,
                tags: vec![1, 99],
                ..n(
                    3,
                    "Ntfy",
                    "Webhook",
                    json!({"url": " https://ntfy.lan/x?k=1 ", "method": 2, "username": "u", "password": "hooksecret"}),
                )
            },
            n(4, "Plain", "Webhook", json!({"url": "http://hooks.lan/h"})),
            crate::import::Notification {
                on_health_issue: false,
                on_health_restored: false,
                on_application_update: true,
                ..n(5, "Updates", "Webhook", json!({"url": "http://hooks.lan/u", "method": 1}))
            },
            n(6, "Chat", "Discord", json!({"webHookUrl": "https://discord.example/x"})),
            n(7, "Odd", "Webhook", json!({"url": "http://hooks.lan/o", "method": 3})),
            n(8, "ntfy", "Webhook", json!({"url": "http://hooks.lan/n"})),
            n(9, "Creds", "Webhook", json!({"url": "http://me:pw@hooks.lan/c"})),
            crate::import::Notification {
                on_grab: true,
                tags: vec![99],
                ..n(10, "Grabs", "Webhook", json!({"url": "http://hooks.lan/g"}))
            },
        ];
        let mut b = Backup {
            notifications,
            tags: vec![(1, "tv".into())],
            tables: vec![("Notifications".into(), 8)],
            ..Backup::default()
        };
        let p = plan(&b, |_| None, 100_000);
        let hook = |id: u32, name: &str, url: &str| crate::store::webhooks::Webhook {
            id,
            name: name.into(),
            url: url.into(),
            put: false,
            username: String::new(),
            password: String::new(),
            on_health_issue: true,
            include_health_warnings: false,
            on_health_restored: true,
            on_grab: false,
            tags: Vec::new(),
        };
        assert_eq!(
            p.webhooks,
            [
                crate::store::webhooks::Webhook {
                    put: true,
                    username: "u".into(),
                    password: "hooksecret".into(),
                    include_health_warnings: true,
                    on_health_restored: false,
                    on_grab: true,
                    tags: vec![1],
                    ..hook(3, "Ntfy", "https://ntfy.lan/x?k=1")
                },
                hook(4, "Plain", "http://hooks.lan/h"),
                crate::store::webhooks::Webhook {
                    on_health_issue: false,
                    on_health_restored: false,
                    ..hook(5, "Updates", "http://hooks.lan/u")
                },
                crate::store::webhooks::Webhook { on_grab: true, ..hook(10, "Grabs", "http://hooks.lan/g") },
            ]
        );
        assert_eq!(notes_of(&p, "notification 3 (Ntfy)"), [(Outcome::Changed, "it held a tag that is not imported")]);
        assert!(notes_of(&p, "notification 4 (Plain)").is_empty());
        assert_eq!(
            notes_of(&p, "notification 5 (Updates)"),
            [(
                Outcome::Changed,
                "its application update events are not sent: dredgr does not update itself; it wants no other event, so it sends nothing until onHealthIssue, onHealthRestored or onGrab is set (`/webhooks`)"
            )]
        );
        assert_eq!(
            notes_of(&p, "notification 10 (Grabs)"),
            [(Outcome::Changed, "it held a tag that is not imported: it is sent the grabs of every indexer")]
        );
        assert_eq!(
            notes_of(&p, "notification 6 (Chat)"),
            [(
                Outcome::NotImported,
                "a Discord notification: dredgr sends its health and grab events to webhooks only (`/webhooks`)"
            )]
        );
        assert_eq!(
            notes_of(&p, "notification 7 (Odd)"),
            [(Outcome::NotImported, "method 3 is neither 1 (POST) nor 2 (PUT)")]
        );
        assert_eq!(
            notes_of(&p, "notification 8 (ntfy)"),
            [(Outcome::NotImported, "another webhook has its name (letter case aside)")]
        );
        assert!(
            notes_of(&p, "notification 9 (Creds)")[0].1.contains("give them as `username` and `password`"),
            "{:?}",
            p.notes
        );
        assert!(notes_of(&p, "table Notifications").is_empty(), "every row read: {:?}", p.notes);
        b.notifications.clear();
        assert_eq!(
            notes_of(&plan(&b, |_| None, 100_000), "table Notifications")[0].0,
            Outcome::NotImported,
            "a table whose columns were not read is reported whole"
        );
    }

    /// An imported definition indexer's session is taken while Prowlarr did not count it
    /// expired (no date counts as not); none of an indexer not imported, of a Generic site or
    /// of a native tracker.
    #[test]
    fn sessions_of_imported_definition_indexers_taken_while_unexpired() {
        let def = summary();
        let session = |indexer_id, expires| PSession {
            indexer_id,
            cookies: vec![("uid".into(), "7".into()), ("pass".into(), format!("p{indexer_id}"))],
            expires,
        };
        let mut b = backup();
        b.indexers.push(indexer(12, "FL", "FileList", json!({"username": "me", "passkey": "pk"})));
        b.indexers.push(indexer(13, "GPW", "GreatPosterWall", json!({"username": "me", "password": "pw"})));
        let with =
            |sessions| plan(&Backup { sessions, ..b.clone() }, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        for (expires, taken) in [(Some(100_001), true), (None, true), (Some(100_000), false), (Some(5), false)] {
            let p = with(vec![session(1, expires)]);
            assert_eq!(p.sessions.len(), usize::from(taken), "{expires:?}");
            if taken {
                assert_eq!(
                    p.sessions[0],
                    (1, vec![("uid".to_string(), "7".to_string()), ("pass".into(), "p1".into())])
                );
            }
        }
        let (definition_missing, generic_sites, no_indexer, native) = (2, [4, 6], 9, 12);
        let p = with(vec![
            session(definition_missing, None),
            session(generic_sites[0], None),
            session(generic_sites[1], None),
            session(no_indexer, None),
            session(native, None),
        ]);
        assert!(p.indexers.iter().any(|i| i.id == native && i.native.is_some()), "the native imports");
        assert!(p.sessions.is_empty(), "{:?}", p.sessions);
        let p = with(vec![session(13, None)]);
        assert_eq!(
            p.sessions,
            [(13, vec![("uid".to_string(), "7".to_string()), ("pass".into(), "p13".into())])],
            "a native tracker whose session is its login's cookies"
        );
        assert!(p.notes.iter().all(|n| !n.subject.contains("IndexerStatus")), "{:?}", p.notes);
    }

    /// An imported tracker of AvistaZ's family starts with the token Prowlarr kept in its
    /// stored settings (`token`, golden `native/avistaz.json` group `kept`), and the setting is
    /// not reported dropped; an empty one is no session; another tracker's `token`, an indexer
    /// not imported and a Prowlarr `IndexerStatus` row of a native tracker give none.
    #[test]
    fn avistaz_family_token_taken_as_its_session() {
        let creds = |extra: Value| {
            let mut s = json!({"username": "me", "password": "pw", "pid": "p1d"});
            s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            s
        };
        let backup = Backup {
            indexers: vec![
                indexer(1, "AvistaZ", "AvistaZ", creds(json!({"token": "tokk2"}))),
                indexer(2, "CinemaZ", "CinemaZ", creds(json!({"token": ""}))),
                indexer(3, "AnimeZ", "AnimeZ", creds(json!({"token": "tokz"}))),
                indexer(4, "NoPid", "PrivateHD", json!({"username": "me", "password": "pw", "token": "tokn"})),
                indexer(5, "FL", "FileList", json!({"username": "me", "passkey": "pk", "token": "x"})),
                indexer(6, "ExoticaZ", "ExoticaZ", creds(json!({}))),
            ],
            sessions: vec![PSession { indexer_id: 6, cookies: vec![("sid".into(), "1".into())], expires: None }],
            ..backup()
        };
        let p = plan(&backup, |_| None, 100_000);
        assert_eq!(p.indexers.iter().map(|i| i.id).collect::<Vec<_>>(), [1, 2, 3, 5, 6], "{:?}", p.notes);
        assert_eq!(
            p.sessions,
            [
                (1, vec![("token".to_string(), "tokk2".to_string())]),
                (3, vec![("token".to_string(), "tokz".to_string())])
            ]
        );
        let dropped: Vec<&Note> = p.notes.iter().filter(|n| n.why.contains("\"token\"")).collect();
        assert_eq!(dropped.len(), 1, "only FileList's is reported: {dropped:?}");
        assert!(dropped[0].subject.contains("FL"), "{dropped:?}");
    }

    /// Prowlarr's Lidarr and Whisparr apps are imported with their settings as its app
    /// schema names them (golden `sync/syncmore.json`, `app_schema`); an anime setting stored
    /// with them is not carried; an app dredgr does not sync is reported, not imported.
    #[test]
    fn lidarr_and_whisparr_imported() {
        let backup = Backup {
            apps: vec![
                PApp {
                    id: 4,
                    name: "Lidarr".into(),
                    implementation: "Lidarr".into(),
                    config_contract: String::new(),
                    settings: json!({"prowlarrUrl": "http://dredgr:9797", "baseUrl": "http://lidarr:8686/", "apiKey": "lk", "syncCategories": [3000, 3040], "animeSyncCategories": [5070], "syncRejectBlocklistedTorrentHashesWhileGrabbing": true}),
                    sync_level: 1,
                    tags: vec![],
                },
                PApp {
                    id: 5,
                    name: "Whisparr".into(),
                    implementation: "Whisparr".into(),
                    config_contract: String::new(),
                    settings: json!({"baseUrl": "http://whisparr:6969", "apiKey": "wk"}),
                    sync_level: 2,
                    tags: vec![],
                },
                PApp {
                    id: 6,
                    name: "Readarr".into(),
                    implementation: "Readarr".into(),
                    config_contract: String::new(),
                    settings: json!({"baseUrl": "http://readarr:8787", "apiKey": "rk"}),
                    sync_level: 2,
                    tags: vec![],
                },
            ],
            ..backup()
        };
        let backup = Backup { mappings: vec![], ..backup };
        let p = plan(&backup, |_| None, 100_000);
        let got: Vec<_> = p
            .apps
            .iter()
            .map(|a| {
                (
                    a.id,
                    a.kind,
                    a.level,
                    a.base_url.as_str(),
                    a.dredgr_url.as_str(),
                    a.sync_categories.clone(),
                    a.anime_categories.clone(),
                    a.anime_standard_format_search,
                    a.reject_blocklisted,
                )
            })
            .collect();
        use crate::sync::{AppKind as K, Level as L};
        let whisparr = K::Whisparr.defaults().1.to_vec();
        assert_eq!(
            got,
            [
                (
                    4,
                    K::Lidarr,
                    L::AddOnly,
                    "http://lidarr:8686",
                    "http://dredgr:9797",
                    vec![3000, 3040],
                    vec![],
                    false,
                    true
                ),
                (
                    5,
                    K::Whisparr,
                    L::Full,
                    "http://whisparr:6969",
                    "http://localhost:9797",
                    whisparr,
                    vec![],
                    false,
                    false
                ),
            ]
        );
        assert_eq!(
            notes_of(&p, "app 6 (Readarr)"),
            [(Outcome::NotImported, "dredgr syncs Sonarr, Radarr, Lidarr and Whisparr, not Readarr")]
        );
    }

    /// A tracker Prowlarr runs with its own code that dredgr has natively is imported
    /// as dredgr's native tracker, its settings read by the names Prowlarr stores them under
    /// (its schema's): the default address when none is stored, limits and seed options as for
    /// any indexer, its app entries kept. One without a required credential is refused naming
    /// it; a value of the wrong kind is left unset and reported (a secret's value never shown);
    /// a setting dredgr's tracker lacks is dropped and reported.
    #[test]
    fn native_trackers_imported() {
        let backup = Backup {
            indexers: vec![
                indexer(
                    1,
                    "AvistaZ",
                    "AvistaZ",
                    json!({"username": "me", "password": "pw", "pid": "p1d", "freeleechOnly": true, "baseSettings": {"queryLimit": 100, "limitsUnit": 1}, "torrentBaseSettings": {"seedRatio": 1.5, "preferMagnetUrl": false}}),
                ),
                indexer(
                    2,
                    "Mirror",
                    "AvistaZ",
                    json!({"baseUrl": "https://avistaz.example/", "username": "me", "password": "pw", "pid": "p1d", "freeleechOnly": null, "vipExpiration": "2027-01-01", "ratioGuard": "on"}),
                ),
                indexer(3, "NoPid", "AvistaZ", json!({"username": "me", "password": "pw", "pid": null})),
                indexer(
                    4,
                    "Odd",
                    "AvistaZ",
                    json!({"username": "me", "password": "pw", "pid": "p1d", "freeleechOnly": "yes"}),
                ),
                // As Prowlarr stores it (golden `native/animebytes.json`, `stored_settings`), a
                // passkey of 48 characters; one of 31 refused.
                indexer(
                    5,
                    "AB",
                    "AnimeBytes",
                    json!({"username": "me", "passkey": "p".repeat(48), "freeleechOnly": false, "excludeRaw": true, "excludeHentai": false, "searchByYear": false, "enableSonarrCompatibility": true, "useFilenameForSingleEpisodes": false, "addJapaneseTitle": true, "addRomajiTitle": true, "addAlternativeTitle": false, "baseSettings": {"queryLimit": null}}),
                ),
                indexer(17, "AB2", "AnimeBytes", json!({"username": "me", "passkey": "p".repeat(31)})),
                // A tracker Prowlarr runs with its own code that dredgr has not (none of 2.7's:
                // one of a later version).
                indexer(18, "FT", "FutureTracker", json!({})),
                // TorrentPotato and DesiGaane, as Prowlarr stores them: the API
                // URL is TorrentPotato's address.
                indexer(
                    48,
                    "TP",
                    "TorrentPotato",
                    json!({"baseUrl": "https://potato.example/api/potato?format=json", "user": "me", "passkey": "pk-fake"}),
                ),
                indexer(
                    49,
                    "DG",
                    "DesiGaane",
                    json!({"baseUrl": "https://desigaane.rocks/", "username": "me", "password": "pw", "useFreeleechToken": 0}),
                ),
                // Trackers Prowlarr marked obsolete: one a definition replaced, one
                // none did.
                indexer(33, "ST", "SceneTime", json!({"cookie": "uid=1; pass=x", "freeLeechOnly": false})),
                indexer(34, "XT", "Xthor", json!({"passkey": "k"})),
                // As Prowlarr stores it (`apiUser`, where its schema says `aPIUser`; golden
                // `native/ptp.json`, `stored_settings`).
                indexer(
                    6,
                    "PTP",
                    "PassThePopcorn",
                    json!({"apiUser": "me", "apiKey": "k3y", "freeleechOnly": false, "goldenPopcornOnly": true, "baseSettings": {"queryLimit": 150, "limitsUnit": 1}}),
                ),
                // By Prowlarr's implementation name, which is not the name it shows
                // (`BroadcasTheNet`; golden `native/btn.json`, `schema`).
                indexer(
                    7,
                    "BTN",
                    "BroadcastheNet",
                    json!({"apiKey": "btnk3y", "baseSettings": {"queryLimit": 150, "limitsUnit": 1}}),
                ),
                // Multi-selects as Prowlarr stores them, lists of numbers (golden
                // `native/hdbits.json`, `filters`); an empty one; one with a value that is no
                // option.
                indexer(
                    8,
                    "HDB",
                    "HDBits",
                    json!({"username": "me", "apiKey": "pk", "codecs": [1, 5], "mediums": [], "origins": [0, 1], "freeleechOnly": false, "useFilenames": true}),
                ),
                indexer(9, "HDB2", "HDBits", json!({"username": "me", "apiKey": "pk", "codecs": [9], "mediums": [3]})),
                // As Prowlarr stores it (golden `native/beyondhd.json`, `stored_settings`); keys of
                // the 32 characters its validator wants, and one of 31.
                indexer(
                    10,
                    "BHD",
                    "BeyondHD",
                    json!({"apiKey": "k".repeat(32), "rssKey": "r".repeat(32), "freeleechOnly": true, "limitedOnly": false, "refundOnly": false, "rewindOnly": false, "searchTypes": [8, 0]}),
                ),
                indexer(11, "BHD2", "BeyondHD", json!({"apiKey": "k".repeat(31), "rssKey": "r".repeat(32)})),
                // As Prowlarr stores it (golden `native/filelist.json`, `stored_settings`), with
                // its query limit (150 an hour, Prowlarr's default for it).
                indexer(
                    12,
                    "FL",
                    "FileList",
                    json!({"username": "me", "passkey": "pk", "freeleechOnly": false, "baseSettings": {"queryLimit": 150, "limitsUnit": 1}}),
                ),
                // As Prowlarr stores it (golden `native/iptorrents.json`, `stored_settings`): the
                // sort order a number; one that is no option (Prowlarr's API saves it, observed
                // `add-sort-bad`) is left unset; one without its user agent refused.
                indexer(
                    13,
                    "IPT",
                    "IPTorrents",
                    json!({"cookie": "uid=1; pass=p", "userAgent": "Mozilla/5.0", "freeLeechOnly": true, "searchSortBy": 3}),
                ),
                indexer(
                    14,
                    "IPT2",
                    "IPTorrents",
                    json!({"cookie": "uid=1; pass=p", "userAgent": "Mozilla/5.0", "freeLeechOnly": false, "searchSortBy": 9}),
                ),
                indexer(
                    15,
                    "IPT3",
                    "IPTorrents",
                    json!({"cookie": "uid=1; pass=p", "userAgent": null, "searchSortBy": 0}),
                ),
                // As Prowlarr stores it (golden `native/torrentday.json`, `stored_settings`).
                indexer(
                    16,
                    "TD",
                    "TorrentDay",
                    json!({"baseUrl": "https://torrentday.cool/", "cookie": "uid=1; pass=p", "freeLeechOnly": true, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // Torrent RSS Feed as Prowlarr stores it (golden `native/torrentrss.json`,
                // `stored_settings`): the feed's full URL, its query kept, the default size a
                // double; Prowlarr's showRSS preset; one without a URL refused.
                indexer(
                    19,
                    "Feed",
                    "TorrentRssIndexer",
                    json!({"baseUrl": "https://feed.example/rss.php?passkey=pk&cat=5", "cookie": "uid=7; pass=p", "allowZeroSize": false, "defaultReleaseSize": 512.5, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"appMinimumSeeders": 2}}),
                ),
                indexer(
                    20,
                    "showRSS",
                    "TorrentRssIndexer",
                    json!({"baseUrl": "https://showrss.info/other/all.rss", "cookie": null, "allowZeroSize": true, "defaultReleaseSize": 512}),
                ),
                indexer(21, "NoUrl", "TorrentRssIndexer", json!({"baseUrl": "", "allowZeroSize": false})),
                // As Prowlarr stores it (golden `native/nebulance.json`, `stored_settings`).
                indexer(
                    22,
                    "NBL",
                    "Nebulance",
                    json!({"baseUrl": "https://nebulance.io/", "apiKey": "nblk3y", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/mteamtp.json`, `stored_settings`).
                indexer(
                    23,
                    "MT",
                    "MTeamTp",
                    json!({"baseUrl": "https://tp.m-team.cc/", "apiKey": "mtk3y", "freeleechOnly": true, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/greatposterwall.json`, `stored_settings`).
                indexer(
                    24,
                    "GPW",
                    "GreatPosterWall",
                    json!({"baseUrl": "https://greatposterwall.com/", "username": "me", "password": "pw", "cookie": null, "useFreeleechToken": 1, "freeleechOnly": false, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/redacted.json`, `stored_settings`), at the
                // site's old address (moved to the current one when the tracker is built).
                indexer(
                    25,
                    "RED",
                    "Redacted",
                    json!({"baseUrl": "https://redacted.ch/", "apikey": "redk3y", "useFreeleechToken": 2, "freeloadOnly": false, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/orpheus.json`, `stored_settings`).
                indexer(
                    26,
                    "OPS",
                    "Orpheus",
                    json!({"baseUrl": "https://orpheus.network/", "apikey": "opsk3y", "useFreeleechToken": 1, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/secretcinema.json`, `stored_settings`).
                indexer(
                    27,
                    "SC",
                    "SecretCinema",
                    json!({"baseUrl": "https://secret-cinema.pw/", "username": "me", "password": "pw", "useFreeleechToken": 2, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/dicmusic.json`, `stored_settings`), a
                // two-factor account's cookie, at the old address.
                indexer(
                    28,
                    "DIC",
                    "DICMusic",
                    json!({"baseUrl": "https://dicmusic.club/", "username": null, "password": null, "cookie": "session=c1; other=x", "useFreeleechToken": 1, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/brokenstones.json`, `stored_settings`).
                indexer(
                    29,
                    "BS",
                    "BrokenStones",
                    json!({"baseUrl": "https://brokenstones.is/", "username": "me", "password": "pw", "useFreeleechToken": 1, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/libble.json`, `stored_settings`).
                indexer(
                    30,
                    "LBL",
                    "Libble",
                    json!({"baseUrl": "https://libble.me/", "username": "me", "password": "pw", "twoFactorAuthCode": "123456", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/hdtorrents.json`, `stored_settings`), at
                // its second address.
                indexer(
                    31,
                    "HDT",
                    "HDTorrents",
                    json!({"baseUrl": "https://hd-torrents.org/", "username": "me", "password": "pw", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/speedcd.json`, `stored_settings`).
                indexer(
                    32,
                    "SCD",
                    "SpeedCD",
                    json!({"baseUrl": "https://speed.cd/", "username": "me", "password": "pw", "freeleechOnly": true, "excludeArchives": false, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/xspeeds.json`, `stored_settings`).
                indexer(
                    33,
                    "XS",
                    "XSpeeds",
                    json!({"baseUrl": "https://www.xspeeds.eu/", "username": "me", "password": "pw", "freeleechOnly": true, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/bithdtv.json`, `stored_settings`).
                indexer(
                    35,
                    "BHDTV",
                    "BitHDTV",
                    json!({"baseUrl": "https://www.bit-hdtv.com/", "cookie": "uid=1; pass=p", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/torrentbytes.json`, `stored_settings`).
                indexer(
                    36,
                    "TB",
                    "TorrentBytes",
                    json!({"baseUrl": "https://www.torrentbytes.net/", "username": "me", "password": "pw", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/revolutiontt.json`, `stored_settings`).
                indexer(
                    37,
                    "RTT",
                    "RevolutionTT",
                    json!({"baseUrl": "https://revott.me/", "username": "me", "password": "pw", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/pixelhd.json`, `stored_settings`).
                indexer(
                    38,
                    "PxHD",
                    "PixelHD",
                    json!({"baseUrl": "https://pixelhd.me/", "cookie": "session=s", "userAgent": "Agent/1", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/scenehd.json`, `stored_settings`).
                indexer(
                    39,
                    "SHD",
                    "SceneHD",
                    json!({"baseUrl": "https://scenehd.org/", "passkey": "dredgr-fake-scenehd-key-00000001", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores them (goldens `native/speedapp.json`, `retroflix.json`,
                // `stored_settings`): the login's token in `apiKey`, the session.
                indexer(
                    40,
                    "SPA",
                    "SpeedApp",
                    json!({"baseUrl": "https://speedapp.io/", "email": "u@example.test", "password": "p", "apiKey": "tokk2", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                indexer(
                    41,
                    "RFX",
                    "RetroFlix",
                    json!({"baseUrl": "https://retroflix.club/", "email": "u@example.test", "password": "p", "apiKey": null, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/norbits.json`, `stored_settings`).
                indexer(
                    42,
                    "NB",
                    "NorBits",
                    json!({"baseUrl": "https://norbits.net/", "username": "me", "password": "pw", "useFullSearch": true, "freeLeechOnly": false, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/alpharatio.json`, `stored_settings`).
                indexer(
                    43,
                    "AR",
                    "AlphaRatio",
                    json!({"baseUrl": "https://alpharatio.cc/", "username": "me", "password": "pw", "useFreeleechToken": 1, "freeleechOnly": true, "excludeScene": false, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/immortalseed.json`, `stored_settings`).
                indexer(
                    44,
                    "IS",
                    "ImmortalSeed",
                    json!({"baseUrl": "https://immortalseed.me/", "username": "me", "password": "pw", "freeleechOnly": true, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/pretome.json`, `stored_settings`).
                indexer(
                    45,
                    "PTM",
                    "PreToMe",
                    json!({"baseUrl": "https://pretome.info/", "username": "me", "password": "pw", "pin": "1234", "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/torrentsyndikat.json`, `stored_settings`):
                // the release types a list of numbers, kept in the user's order.
                indexer(
                    46,
                    "TS",
                    "TorrentSyndikat",
                    json!({"baseUrl": "https://torrent-syndikat.org/", "apiKey": "dredgr-fake-ts-key-0001", "productsOnly": true, "releaseTypes": [3, 1], "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
                // As Prowlarr stores it (golden `native/uniotaku.json`, `stored_settings`).
                indexer(
                    47,
                    "UO",
                    "Uniotaku",
                    json!({"baseUrl": "https://tracker.uniotaku.com/", "username": "me", "password": "pw", "freeleechOnly": true, "baseSettings": {"queryLimit": null}, "torrentBaseSettings": {"seedRatio": null}}),
                ),
            ],
            apps: vec![PApp {
                id: 1,
                name: "Sonarr".into(),
                implementation: "Sonarr".into(),
                config_contract: String::new(),
                settings: json!({"baseUrl": "http://sonarr:8989", "apiKey": "sk", "syncCategories": [5000]}),
                sync_level: 2,
                tags: vec![],
            }],
            mappings: vec![Mapping { indexer_id: 1, app_id: 1, remote_indexer_id: 40, remote_indexer_name: None }],
            ..backup()
        };
        let p = plan(&backup, |_| None, 100_000);
        assert_eq!(
            p.indexers.iter().map(|i| i.id).collect::<Vec<_>>(),
            [
                1, 2, 4, 5, 48, 49, 6, 7, 8, 9, 10, 12, 13, 14, 16, 19, 20, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32,
                33, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47
            ]
        );
        let az = &p.indexers[0];
        assert_eq!(
            (az.native.as_deref(), az.base_url.as_str(), az.definition.as_deref()),
            (Some("avistaz"), "https://avistaz.to/", None)
        );
        assert_eq!(
            az.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("pid".into(), "p1d".into()),
                ("freeleechOnly".into(), "true".into())
            ]
        );
        assert_eq!(
            (az.options.query_limit, az.options.limits_unit, az.options.seed_ratio),
            (Some(100), crate::config::LimitsUnit::Hour, Some(1.5))
        );
        assert!(notes_of(&p, "indexer 1 (AvistaZ)").is_empty(), "{:?}", p.notes);
        assert_eq!(p.entries, [(1, vec![Entry { entry: 40, indexer: 1, key: key_digest("prowlarrkey") }])]);
        let mirror = &p.indexers[1];
        assert_eq!((mirror.base_url.as_str(), mirror.settings.len()), ("https://avistaz.example/", 3));
        assert_eq!(
            notes_of(&p, "indexer 2 (Mirror)"),
            [(Outcome::Changed, "setting \"ratioGuard\": dredgr's AvistaZ has no such setting: dropped")]
        );
        assert_eq!(
            mirror.options.vip_expiration.as_deref(),
            Some("2027-01-01"),
            "a VIP's last day is every kind's option in dredgr"
        );
        let refused = notes_of(&p, "indexer 3 (NoPid)");
        assert!(
            refused.len() == 1 && refused[0].0 == Outcome::NotImported && refused[0].1.contains("pid"),
            "{refused:?}"
        );
        assert_eq!(
            notes_of(&p, "indexer 4 (Odd)"),
            [(Outcome::Changed, "setting \"freeleechOnly\": \"yes\" is not what it takes: left unset")]
        );
        assert!(!p.indexers[2].settings.iter().any(|(k, _)| k == "freeleechOnly"));
        let mut changes = Vec::new();
        let spec = dredgr_native::spec("avistaz").expect("avistaz");
        let read =
            native_settings(&json!({"username": "me", "password": ["secretpart"], "pid": 7}), spec, &mut changes);
        assert_eq!(
            read.iter().map(|s| (s.name.as_str(), s.value.as_deref())).collect::<Vec<_>>(),
            [("pid", Some("7")), ("username", Some("me"))]
        );
        assert_eq!(changes, ["setting \"password\": a value is not what it takes: left unset"]);
        assert!(notes_of(&p, "indexer 18 (FT)")[0].1.contains("dredgr has none for it yet"));
        let tp = p.indexers.iter().find(|i| i.id == 48).expect("TorrentPotato taken");
        assert_eq!(
            (tp.native.as_deref(), tp.base_url.as_str()),
            (Some("torrentpotato"), "https://potato.example/api/potato?format=json")
        );
        let dg = p.indexers.iter().find(|i| i.id == 49).expect("DesiGaane taken");
        assert_eq!((dg.native.as_deref(), dg.base_url.as_str()), (Some("desigaane"), "https://desigaane.rocks/"));
        assert_eq!(
            notes_of(&p, "indexer 33 (ST)"),
            [(
                Outcome::NotImported,
                "Prowlarr no longer offers its own code for it (SceneTime, marked obsolete): the definition `scenetime-api` (it asks for the site's API key) took its place; add that instead"
            )]
        );
        assert_eq!(
            notes_of(&p, "indexer 34 (XT)"),
            [(
                Outcome::NotImported,
                "Prowlarr no longer offers it (Xthor, marked obsolete) and no definition took its place"
            )]
        );
        let ab = p.indexers.iter().find(|i| i.id == 5).expect("AnimeBytes taken");
        assert_eq!((ab.native.as_deref(), ab.base_url.as_str()), (Some("animebytes"), "https://animebytes.tv/"));
        assert!(
            ab.settings.iter().any(|(k, v)| k == "excludeRaw" && v == "true")
                && ab.settings.iter().any(|(k, v)| k == "addAlternativeTitle" && v == "false"),
            "{:?}",
            ab.settings
        );
        assert!(notes_of(&p, "indexer 5 (AB)").is_empty(), "{:?}", p.notes);
        assert_eq!(
            notes_of(&p, "indexer 17 (AB2)"),
            [(
                Outcome::NotImported,
                "settings: AnimeBytes: setting passkey must be 32, 48 or 56 characters long, not 31."
            )]
        );
        let td = p.indexers.iter().find(|i| i.id == 16).expect("TorrentDay taken");
        assert_eq!((td.native.as_deref(), td.base_url.as_str()), (Some("torrentday"), "https://torrentday.cool/"));
        assert_eq!(
            td.settings,
            [("cookie".to_string(), "uid=1; pass=p".to_string()), ("freeLeechOnly".into(), "true".into())]
        );
        let nbl = p.indexers.iter().find(|i| i.id == 22).expect("Nebulance taken");
        assert_eq!(
            (nbl.native.as_deref(), nbl.base_url.as_str(), nbl.settings.as_slice()),
            (Some("nebulance"), "https://nebulance.io/", &[("apiKey".to_string(), "nblk3y".to_string())][..])
        );
        let mt = p.indexers.iter().find(|i| i.id == 23).expect("M-Team - TP taken");
        assert_eq!((mt.native.as_deref(), mt.base_url.as_str()), (Some("mteamtp"), "https://tp.m-team.cc/"));
        assert_eq!(mt.settings, [("apiKey".to_string(), "mtk3y".to_string()), ("freeleechOnly".into(), "true".into())]);
        let gpw = p.indexers.iter().find(|i| i.id == 24).expect("GreatPosterWall taken");
        assert_eq!(
            (gpw.native.as_deref(), gpw.base_url.as_str()),
            (Some("greatposterwall"), "https://greatposterwall.com/")
        );
        assert_eq!(
            gpw.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("useFreeleechToken".into(), "1".into()),
                ("freeleechOnly".into(), "false".into())
            ]
        );
        let red = p.indexers.iter().find(|i| i.id == 25).expect("Redacted taken");
        assert_eq!((red.native.as_deref(), red.base_url.as_str()), (Some("redacted"), "https://redacted.ch/"));
        assert_eq!(
            red.settings,
            [
                ("apikey".to_string(), "redk3y".to_string()),
                ("useFreeleechToken".into(), "2".into()),
                ("freeloadOnly".into(), "false".into())
            ]
        );
        let ops = p.indexers.iter().find(|i| i.id == 26).expect("Orpheus taken");
        assert_eq!((ops.native.as_deref(), ops.base_url.as_str()), (Some("orpheus"), "https://orpheus.network/"));
        assert_eq!(
            ops.settings,
            [("apikey".to_string(), "opsk3y".to_string()), ("useFreeleechToken".into(), "1".into())]
        );
        let sc = p.indexers.iter().find(|i| i.id == 27).expect("Secret Cinema taken");
        assert_eq!((sc.native.as_deref(), sc.base_url.as_str()), (Some("secretcinema"), "https://secret-cinema.pw/"));
        assert_eq!(
            sc.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("useFreeleechToken".into(), "2".into())
            ]
        );
        let dic = p.indexers.iter().find(|i| i.id == 28).expect("DICMusic taken");
        assert_eq!((dic.native.as_deref(), dic.base_url.as_str()), (Some("dicmusic"), "https://dicmusic.club/"));
        assert_eq!(
            dic.settings,
            [("cookie".to_string(), "session=c1; other=x".to_string()), ("useFreeleechToken".into(), "1".into())]
        );
        let bs = p.indexers.iter().find(|i| i.id == 29).expect("BrokenStones taken");
        assert_eq!((bs.native.as_deref(), bs.base_url.as_str()), (Some("brokenstones"), "https://brokenstones.is/"));
        assert_eq!(
            bs.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("useFreeleechToken".into(), "1".into())
            ]
        );
        let lbl = p.indexers.iter().find(|i| i.id == 30).expect("Libble taken");
        assert_eq!((lbl.native.as_deref(), lbl.base_url.as_str()), (Some("libble"), "https://libble.me/"));
        assert_eq!(
            lbl.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("twoFactorAuthCode".into(), "123456".into())
            ]
        );
        let hdt = p.indexers.iter().find(|i| i.id == 31).expect("HD-Torrents taken");
        assert_eq!((hdt.native.as_deref(), hdt.base_url.as_str()), (Some("hdtorrents"), "https://hd-torrents.org/"));
        assert_eq!(hdt.settings, [("username".to_string(), "me".to_string()), ("password".into(), "pw".into())]);
        let scd = p.indexers.iter().find(|i| i.id == 32).expect("Speed.CD taken");
        assert_eq!((scd.native.as_deref(), scd.base_url.as_str()), (Some("speedcd"), "https://speed.cd/"));
        assert_eq!(
            scd.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("freeleechOnly".into(), "true".into()),
                ("excludeArchives".into(), "false".into())
            ]
        );
        let xs = p.indexers.iter().find(|i| i.id == 33).expect("XSpeeds taken");
        assert_eq!((xs.native.as_deref(), xs.base_url.as_str()), (Some("xspeeds"), "https://www.xspeeds.eu/"));
        assert_eq!(
            xs.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("freeleechOnly".into(), "true".into())
            ]
        );
        let bhd = p.indexers.iter().find(|i| i.id == 35).expect("BitHDTV taken");
        assert_eq!((bhd.native.as_deref(), bhd.base_url.as_str()), (Some("bithdtv"), "https://www.bit-hdtv.com/"));
        assert_eq!(bhd.settings, [("cookie".to_string(), "uid=1; pass=p".to_string())]);
        let tb = p.indexers.iter().find(|i| i.id == 36).expect("TorrentBytes taken");
        assert_eq!(
            (tb.native.as_deref(), tb.base_url.as_str()),
            (Some("torrentbytes"), "https://www.torrentbytes.net/")
        );
        assert_eq!(tb.settings, [("username".to_string(), "me".to_string()), ("password".into(), "pw".into())]);
        let rtt = p.indexers.iter().find(|i| i.id == 37).expect("RevolutionTT taken");
        assert_eq!((rtt.native.as_deref(), rtt.base_url.as_str()), (Some("revolutiontt"), "https://revott.me/"));
        assert_eq!(rtt.settings, [("username".to_string(), "me".to_string()), ("password".into(), "pw".into())]);
        let pxhd = p.indexers.iter().find(|i| i.id == 38).expect("PiXELHD taken");
        assert_eq!((pxhd.native.as_deref(), pxhd.base_url.as_str()), (Some("pixelhd"), "https://pixelhd.me/"));
        assert_eq!(
            pxhd.settings,
            [("cookie".to_string(), "session=s".to_string()), ("userAgent".into(), "Agent/1".into())]
        );
        let shd = p.indexers.iter().find(|i| i.id == 39).expect("SceneHD taken");
        assert_eq!((shd.native.as_deref(), shd.base_url.as_str()), (Some("scenehd"), "https://scenehd.org/"));
        assert_eq!(shd.settings, [("passkey".to_string(), "dredgr-fake-scenehd-key-00000001".to_string())]);
        let spa = p.indexers.iter().find(|i| i.id == 40).expect("SpeedApp taken");
        assert_eq!((spa.native.as_deref(), spa.settings.len()), (Some("speedapp"), 2));
        assert!(p.sessions.contains(&(40, vec![("token".to_string(), "tokk2".to_string())])), "{:?}", p.sessions);
        assert!(!p.sessions.iter().any(|(id, _)| *id == 41), "{:?}", p.sessions);
        assert_eq!(p.indexers.iter().find(|i| i.id == 41).and_then(|i| i.native.as_deref()), Some("retroflix"));
        let nb = p.indexers.iter().find(|i| i.id == 42).expect("NorBits taken");
        assert_eq!((nb.native.as_deref(), nb.base_url.as_str()), (Some("norbits"), "https://norbits.net/"));
        assert_eq!(
            nb.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("useFullSearch".into(), "true".into()),
                ("freeLeechOnly".into(), "false".into())
            ]
        );
        assert!(notes_of(&p, "indexer 42 (NB)").is_empty(), "{:?}", p.notes);
        let ar = p.indexers.iter().find(|i| i.id == 43).expect("AlphaRatio taken");
        assert_eq!((ar.native.as_deref(), ar.base_url.as_str()), (Some("alpharatio"), "https://alpharatio.cc/"));
        assert_eq!(
            ar.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("useFreeleechToken".into(), "1".into()),
                ("freeleechOnly".into(), "true".into()),
                ("excludeScene".into(), "false".into())
            ]
        );
        assert!(notes_of(&p, "indexer 43 (AR)").is_empty(), "{:?}", p.notes);
        let is = p.indexers.iter().find(|i| i.id == 44).expect("ImmortalSeed taken");
        assert_eq!((is.native.as_deref(), is.base_url.as_str()), (Some("immortalseed"), "https://immortalseed.me/"));
        assert_eq!(
            is.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("freeleechOnly".into(), "true".into())
            ]
        );
        assert!(notes_of(&p, "indexer 44 (IS)").is_empty(), "{:?}", p.notes);
        let ptm = p.indexers.iter().find(|i| i.id == 45).expect("PreToMe taken");
        assert_eq!((ptm.native.as_deref(), ptm.base_url.as_str()), (Some("pretome"), "https://pretome.info/"));
        assert_eq!(
            ptm.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("pin".into(), "1234".into())
            ]
        );
        assert!(notes_of(&p, "indexer 45 (PTM)").is_empty(), "{:?}", p.notes);
        let ts = p.indexers.iter().find(|i| i.id == 46).expect("TorrentSyndikat taken");
        assert_eq!(
            (ts.native.as_deref(), ts.base_url.as_str()),
            (Some("torrentsyndikat"), "https://torrent-syndikat.org/")
        );
        assert_eq!(
            ts.settings,
            [
                ("apiKey".to_string(), "dredgr-fake-ts-key-0001".to_string()),
                ("productsOnly".into(), "true".into()),
                ("releaseTypes".into(), "3,1".into())
            ]
        );
        assert!(notes_of(&p, "indexer 46 (TS)").is_empty(), "{:?}", p.notes);
        let uo = p.indexers.iter().find(|i| i.id == 47).expect("UniOtaku taken");
        assert_eq!((uo.native.as_deref(), uo.base_url.as_str()), (Some("uniotaku"), "https://tracker.uniotaku.com/"));
        assert_eq!(
            uo.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("password".into(), "pw".into()),
                ("freeleechOnly".into(), "true".into())
            ]
        );
        assert!(notes_of(&p, "indexer 47 (UO)").is_empty(), "{:?}", p.notes);
        assert!(
            notes_of(&p, "indexer 40 (SPA)").is_empty() && notes_of(&p, "indexer 41 (RFX)").is_empty(),
            "{:?}",
            p.notes
        );
        assert!(notes_of(&p, "indexer 22 (NBL)").is_empty(), "{:?}", p.notes);
        let ipt = p.indexers.iter().find(|i| i.id == 13).expect("IPTorrents taken");
        assert_eq!((ipt.native.as_deref(), ipt.base_url.as_str()), (Some("iptorrents"), "https://iptorrents.com/"));
        assert_eq!(
            ipt.settings,
            [
                ("cookie".to_string(), "uid=1; pass=p".to_string()),
                ("userAgent".into(), "Mozilla/5.0".into()),
                ("freeLeechOnly".into(), "true".into()),
                ("searchSortBy".into(), "3".into())
            ]
        );
        let ipt2 = p.indexers.iter().find(|i| i.id == 14).expect("IPTorrents taken");
        assert!(!ipt2.settings.iter().any(|(k, _)| k == "searchSortBy"), "{:?}", ipt2.settings);
        assert_eq!(
            notes_of(&p, "indexer 14 (IPT2)"),
            [(Outcome::Changed, "setting \"searchSortBy\": 9 is not what it takes: left unset")]
        );
        assert!(
            notes_of(&p, "indexer 15 (IPT3)")[0].1.contains("userAgent"),
            "{:?}",
            notes_of(&p, "indexer 15 (IPT3)")
        );
        let ptp = p.indexers.iter().find(|i| i.id == 6).expect("taken");
        assert_eq!((ptp.native.as_deref(), ptp.base_url.as_str()), (Some("ptp"), "https://passthepopcorn.me/"));
        assert_eq!(
            ptp.settings,
            [
                ("apiUser".to_string(), "me".to_string()),
                ("apiKey".into(), "k3y".into()),
                ("freeleechOnly".into(), "false".into()),
                ("goldenPopcornOnly".into(), "true".into())
            ]
        );
        assert_eq!((ptp.options.query_limit, ptp.options.limits_unit), (Some(150), crate::config::LimitsUnit::Hour));
        assert!(notes_of(&p, "indexer 6 (PTP)").is_empty(), "{:?}", p.notes);
        let btn = p.indexers.iter().find(|i| i.id == 7).expect("taken");
        assert_eq!(
            (btn.native.as_deref(), btn.base_url.as_str(), btn.settings.as_slice()),
            (Some("btn"), "https://api.broadcasthe.net/", &[("apiKey".to_string(), "btnk3y".to_string())][..])
        );
        assert!(notes_of(&p, "indexer 7 (BTN)").is_empty(), "{:?}", p.notes);
        let hdb = p.indexers.iter().find(|i| i.id == 8).expect("taken");
        assert_eq!((hdb.native.as_deref(), hdb.base_url.as_str()), (Some("hdbits"), "https://hdbits.org/"));
        let mut got = hdb.settings.clone();
        got.sort();
        let want: Vec<(String, String)> = [
            ("apiKey", "pk"),
            ("codecs", "1,5"),
            ("freeleechOnly", "false"),
            ("mediums", ""),
            ("origins", "0,1"),
            ("useFilenames", "true"),
            ("username", "me"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(got, want);
        assert!(notes_of(&p, "indexer 8 (HDB)").is_empty(), "{:?}", p.notes);
        assert_eq!(
            notes_of(&p, "indexer 9 (HDB2)"),
            [(Outcome::Changed, "setting \"codecs\": [9] is not among its options: left unset")]
        );
        assert!(
            p.indexers
                .iter()
                .find(|i| i.id == 9)
                .expect("taken")
                .settings
                .iter()
                .any(|(k, v)| k == "mediums" && v == "3")
        );
        let bhd = p.indexers.iter().find(|i| i.id == 10).expect("taken");
        assert_eq!(
            (bhd.id, bhd.native.as_deref(), bhd.base_url.as_str()),
            (10, Some("beyondhd"), "https://beyond-hd.me/")
        );
        assert!(bhd.settings.iter().any(|(k, v)| k == "searchTypes" && v == "8,0"), "{:?}", bhd.settings);
        assert!(notes_of(&p, "indexer 10 (BHD)").is_empty(), "{:?}", p.notes);
        assert_eq!(
            notes_of(&p, "indexer 11 (BHD2)"),
            [(Outcome::NotImported, "settings: BeyondHD: setting apiKey must be 32 characters long, not 31.")]
        );
        let fl = p.indexers.iter().find(|i| i.id == 12).expect("taken");
        assert_eq!((fl.id, fl.native.as_deref(), fl.base_url.as_str()), (12, Some("filelist"), "https://filelist.io/"));
        assert_eq!(
            fl.settings,
            [
                ("username".to_string(), "me".to_string()),
                ("passkey".into(), "pk".into()),
                ("freeleechOnly".into(), "false".into())
            ]
        );
        assert_eq!((fl.options.query_limit, fl.options.limits_unit), (Some(150), crate::config::LimitsUnit::Hour));
        assert!(notes_of(&p, "indexer 12 (FL)").is_empty(), "{:?}", p.notes);
        let feed = p.indexers.iter().find(|i| i.id == 19).expect("taken");
        assert_eq!(
            (feed.native.as_deref(), feed.base_url.as_str()),
            (Some("torrentrss"), "https://feed.example/rss.php?passkey=pk&cat=5")
        );
        assert_eq!(
            feed.settings,
            [
                ("cookie".to_string(), "uid=7; pass=p".to_string()),
                ("allowZeroSize".into(), "false".into()),
                ("defaultReleaseSize".into(), "512.5".into())
            ]
        );
        assert_eq!(feed.options.minimum_seeders, Some(2));
        assert!(notes_of(&p, "indexer 19 (Feed)").is_empty(), "{:?}", p.notes);
        let show = p.indexers.iter().find(|i| i.id == 20).expect("taken");
        assert_eq!(
            (show.base_url.as_str(), show.settings.as_slice()),
            (
                "https://showrss.info/other/all.rss",
                &[("allowZeroSize".to_string(), "true".to_string()), ("defaultReleaseSize".into(), "512".into())][..]
            )
        );
        assert!(notes_of(&p, "indexer 20 (showRSS)").is_empty(), "{:?}", p.notes);
        let refused = notes_of(&p, "indexer 21 (NoUrl)");
        assert!(
            refused.len() == 1 && refused[0].0 == Outcome::NotImported && refused[0].1.contains("baseUrl"),
            "{refused:?}"
        );
    }

    fn proxy(id: u32, name: &str, implementation: &str, settings: Value, tags: Vec<u32>) -> super::super::Proxy {
        super::super::Proxy { id, name: name.into(), implementation: implementation.into(), settings, tags }
    }

    fn on(p: &Plan) -> Vec<(u32, bool)> {
        p.indexers.iter().map(|i| (i.id, i.options.enable)).collect()
    }

    /// Prowlarr's history cleanup days are dredgr's `historyDays`, 0 (keep all)
    /// included; a value dredgr cannot take is reported and its default kept.
    #[test]
    fn the_history_is_kept_as_long_as_prowlarr_kept_it() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let days = |p: &Plan| p.settings.iter().find(|(n, _)| *n == Name::HistoryDays).map(|(_, v)| v.clone());
        let mut b = backup();
        assert_eq!(days(&planned(&b)), None, "not in the table: Prowlarr's default, dredgr's too");
        for (v, want) in [("45", "45"), ("0", "0"), (" 7 ", "7")] {
            b.config = vec![("historycleanupdays".into(), v.into())];
            let p = planned(&b);
            assert_eq!(days(&p).as_deref(), Some(want), "{v:?}");
            assert!(notes_of(&p, "history cleanup days").is_empty());
        }
        for v in ["-1", "forever", "36501"] {
            b.config = vec![("historycleanupdays".into(), v.into())];
            let p = planned(&b);
            assert_eq!(days(&p), None, "{v:?}");
            assert!(
                notes_of(&p, "history cleanup days")
                    .iter()
                    .any(|(o, w)| *o == Outcome::NotImported && w.ends_with("dredgr keeps 30 days")),
                "{v:?}: {:?}",
                p.notes
            );
        }
    }

    /// Prowlarr's backup interval and retention are dredgr's, a value dredgr cannot take
    /// reported and its default kept; Prowlarr's folder is reported, not taken.
    #[test]
    fn scheduled_backups_as_prowlarr_made_them() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let set = |p: &Plan, name: Name| p.settings.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        let mut b = backup();
        let p = planned(&b);
        assert_eq!(
            (set(&p, Name::BackupIntervalDays), set(&p, Name::BackupRetentionDays), set(&p, Name::BackupFolder)),
            (None, None, None),
            "not in the table: Prowlarr's defaults, dredgr's too"
        );
        b.config = vec![
            ("backupinterval".into(), "3".into()),
            ("backupretention".into(), " 60 ".into()),
            ("backupfolder".into(), "RigBackups".into()),
        ];
        let p = planned(&b);
        assert_eq!(
            (
                set(&p, Name::BackupIntervalDays).as_deref(),
                set(&p, Name::BackupRetentionDays).as_deref(),
                set(&p, Name::BackupFolder)
            ),
            (Some("3"), Some("60"), None)
        );
        assert!(
            notes_of(&p, "backup folder")
                .iter()
                .any(|(o, w)| *o == Outcome::NotImported && w.starts_with("\"RigBackups\" is Prowlarr's folder")),
            "{:?}",
            p.notes
        );
        assert!(notes_of(&p, "backup interval").is_empty() && notes_of(&p, "backup retention").is_empty());
        b.config = vec![
            ("backupinterval".into(), "400".into()),
            ("backupretention".into(), "0".into()),
            ("backupfolder".into(), "".into()),
        ];
        let p = planned(&b);
        assert_eq!((set(&p, Name::BackupIntervalDays), set(&p, Name::BackupRetentionDays)), (None, None));
        assert!(
            notes_of(&p, "backup interval")
                .iter()
                .any(|(o, w)| *o == Outcome::NotImported && w.ends_with("dredgr keeps 7 days")),
            "{:?}",
            p.notes
        );
        assert!(
            notes_of(&p, "backup retention")
                .iter()
                .any(|(o, w)| *o == Outcome::NotImported && w.ends_with("dredgr keeps 28 days")),
            "{:?}",
            p.notes
        );
        assert!(notes_of(&p, "backup folder").is_empty());
    }

    /// The key of Prowlarr's download links is taken as Prowlarr made it (32 characters);
    /// any other value is reported, not taken; none, nothing said.
    #[test]
    fn prowlarrs_link_key_is_taken() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let mut b = backup();
        let p = planned(&b);
        assert_eq!((p.prowlarr_link_key.clone(), notes_of(&p, "download protection key")), (None, Vec::new()));
        b.config = vec![("downloadprotectionkey".into(), "8ef0385ef60247219dcd71afbd141181".into())];
        let p = planned(&b);
        assert_eq!(
            (p.prowlarr_link_key.as_deref(), notes_of(&p, "download protection key")),
            (Some("8ef0385ef60247219dcd71afbd141181"), Vec::new())
        );
        for v in ["", "8ef0385ef60247219dcd71afbd14118", "8ef0385ef60247219dcd71afbd1411812"] {
            b.config = vec![("downloadprotectionkey".into(), v.into())];
            let p = planned(&b);
            assert_eq!(p.prowlarr_link_key.as_deref(), None, "{v:?}");
            assert!(
                notes_of(&p, "download protection key")
                    .iter()
                    .any(|(o, w)| *o == Outcome::NotImported && w.ends_with("answer 404")),
                "{v:?}: {:?}",
                p.notes
            );
        }
    }

    /// Prowlarr's `LogLevel`: its default `debug` leaves dredgr's default (and
    /// says so), `trace` is dredgr's `debug`, `info` is taken; a level dredgr has not is reported.
    #[test]
    fn the_log_level_as_the_user_chose_it_in_prowlarr() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let level = |p: &Plan| p.settings.iter().find(|(n, _)| *n == Name::LogLevel).map(|(_, v)| v.clone());
        let mut b = backup();
        assert_eq!(level(&planned(&b)), None);
        for (v, want, said) in [
            ("debug", None, Some(Outcome::Changed)),
            ("Debug", None, Some(Outcome::Changed)),
            ("trace", Some("debug"), Some(Outcome::Changed)),
            ("info", Some("info"), None),
            ("Warn", Some("warn"), None),
            ("", None, None),
            ("fatal", None, Some(Outcome::NotImported)),
        ] {
            b.config_xml.retain(|(k, _)| k != "LogLevel");
            b.config_xml.push(("LogLevel".into(), v.into()));
            let p = planned(&b);
            assert_eq!(level(&p).as_deref(), want, "{v:?}");
            let notes = notes_of(&p, "config.xml LogLevel");
            assert_eq!(notes.first().map(|n| n.0), said, "{v:?}: {notes:?}");
        }
    }

    /// Prowlarr's own HTTPS is one warning, only with `EnableSsl` true: dredgr serves
    /// plain HTTP, a reverse proxy adds HTTPS (the user docs named); the certificate's path and
    /// password are never in the report.
    #[test]
    fn prowlarr_s_https_is_one_warning_naming_the_proxy() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let ssl_notes = |p: &Plan| {
            p.notes
                .iter()
                .filter(|n| n.subject.starts_with("config.xml Ssl") || n.subject == "config.xml EnableSsl")
                .map(|n| (n.subject.clone(), n.outcome, n.why.clone()))
                .collect::<Vec<_>>()
        };
        let with = |enable: &str, port: &str| {
            let mut b = backup();
            b.config_xml.extend(
                [
                    ("EnableSsl", enable),
                    ("SslPort", port),
                    ("SslCertPath", "/config/secret-cert.pfx"),
                    ("SslCertPassword", "hunter2-cert-pw"),
                ]
                .map(|(k, v)| (k.to_string(), v.to_string())),
            );
            planned(&b)
        };
        for off in ["False", "false", ""] {
            assert_eq!(ssl_notes(&with(off, "6969")), vec![], "{off:?}");
        }
        for (on, port, said) in [
            ("True", "6969", "Prowlarr served HTTPS itself (port 6969); "),
            ("true", "", "Prowlarr served HTTPS itself; "),
        ] {
            let p = with(on, port);
            let notes = ssl_notes(&p);
            assert_eq!(notes.len(), 1, "{on:?}: {notes:?}");
            let (subject, outcome, why) = &notes[0];
            assert_eq!((subject.as_str(), *outcome), ("config.xml EnableSsl", Outcome::NotImported));
            assert!(
                why.starts_with(said)
                    && why.contains("plain HTTP")
                    && why.contains("reverse proxy")
                    && why.contains("\"HTTPS and reverse proxies\""),
                "{why}"
            );
            let all = format!("{:?}", p.notes);
            assert!(!all.contains("hunter2-cert-pw") && !all.contains("secret-cert.pfx"), "{all}");
        }
    }

    /// The sign-in as Prowlarr's `config.xml` and `Users` row hold it: Basic and
    /// an older Prowlarr's `AuthenticationEnabled` become forms; `AllowedHosts` without its IP
    /// addresses (dredgr takes them always); a salted row is the user, an unsalted legacy one is
    /// not (the method kept, so the GUI asks for a login); `TrustedNetworks` stays reported.
    #[test]
    fn the_sign_in_as_prowlarr_holds_it() {
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let auth = |p: &Plan| {
            p.settings
                .iter()
                .filter(|(n, _)| {
                    matches!(n, Name::AuthenticationMethod | Name::AuthenticationRequired | Name::AllowedHosts)
                })
                .map(|(n, v)| format!("{}={v}", n.key()))
                .collect::<Vec<_>>()
        };
        let with = |pairs: &[(&str, &str)]| {
            let mut b = backup();
            b.config_xml.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            b
        };
        let p = planned(&backup());
        assert!(auth(&p).is_empty() && p.user.is_none());
        let p = planned(&with(&[
            ("AuthenticationMethod", "Forms"),
            ("AuthenticationRequired", "DisabledForLocalAddresses"),
            ("AllowedHosts", "NAS.lan, 192.168.1.5,[::1], ::1,dredgr"),
            ("TrustedNetworks", "10.0.0.0/8"),
        ]));
        assert_eq!(
            auth(&p),
            [
                "authenticationMethod=forms",
                "authenticationRequired=disabledForLocalAddresses",
                "allowedHosts=nas.lan,dredgr"
            ]
        );
        assert_eq!(notes_of(&p, "config.xml TrustedNetworks").first().map(|n| n.0), Some(Outcome::NotImported));
        for (pairs, want) in [
            (&[("AuthenticationMethod", "Basic")][..], "forms"),
            (&[("AuthenticationEnabled", "True")][..], "forms"),
            (&[("AuthenticationEnabled", "True"), ("AuthenticationMethod", "External")][..], "external"),
            (&[("AuthenticationMethod", "None")][..], "none"),
        ] {
            let p = planned(&with(pairs));
            assert_eq!(auth(&p), [format!("authenticationMethod={want}")], "{pairs:?}");
            let changed = p
                .notes
                .iter()
                .any(|n| n.subject.starts_with("config.xml Authentication") && n.outcome == Outcome::Changed);
            assert_eq!(changed, want == "forms", "{pairs:?}: {:?}", p.notes);
        }
        let p = planned(&with(&[("AuthenticationEnabled", "False")]));
        assert!(
            auth(&p).is_empty() && p.notes.iter().all(|n| !n.subject.starts_with("config.xml Auth")),
            "{:?}",
            p.notes
        );
        let p = planned(&with(&[("AuthenticationRequired", "Sometimes"), ("AllowedHosts", "bad host")]));
        assert!(auth(&p).is_empty());
        assert_eq!(
            (notes_of(&p, "config.xml AuthenticationRequired").len(), notes_of(&p, "config.xml AllowedHosts").len()),
            (1, 1)
        );

        let mut b = with(&[("AuthenticationMethod", "Forms")]);
        let salted = crate::import::User {
            username: "RigUser".into(),
            password: "9Y/Jw5Xb6OcN6G98y/cDu9LoRae83Vo3TlUlULlXzZo=".into(),
            salt: Some("AAECAwQFBgcICQoLDA0ODw==".into()),
            iterations: Some(10_000),
        };
        b.user = Some(salted.clone());
        let p = planned(&b);
        let user = p.user.as_ref().expect("the user");
        assert_eq!(
            (user.username.as_str(), user.hash.text(), user.hash.outdated()),
            (
                "riguser",
                "pbkdf2-sha512$10000$AAECAwQFBgcICQoLDA0ODw==$9Y/Jw5Xb6OcN6G98y/cDu9LoRae83Vo3TlUlULlXzZo=".to_string(),
                true
            )
        );
        assert!(notes_of(&p, "table Users").is_empty());
        assert!(
            !format!("{b:?}{p:?}").contains("9Y/Jw5Xb") && !format!("{b:?}").contains("AAECAwQF"),
            "no hash or salt in a Debug"
        );
        b.user = Some(crate::import::User {
            password: "5e884898da28047151d0e56f8dc6292773603d0d6aabbdd62a11ef721d1542d8".into(),
            salt: None,
            iterations: None,
            ..salted.clone()
        });
        let p = planned(&b);
        assert!(p.user.is_none(), "a legacy unsalted row is not the user");
        assert_eq!(auth(&p), ["authenticationMethod=forms"], "kept: the GUI asks for a login");
        let notes = notes_of(&p, "table Users");
        assert!(notes.len() == 1 && notes[0].0 == Outcome::NotImported && notes[0].1.contains("unsalted"), "{notes:?}");
        b.user = Some(crate::import::User { iterations: Some(1), ..salted });
        let p = planned(&b);
        assert!(p.user.is_none() && notes_of(&p, "table Users").len() == 1, "a hash dredgr does not read is reported");
    }

    /// Proxies, FlareSolverrs and the global proxy are imported with their ids,
    /// and the indexers they carry stay on; an indexer whose requests would go another way than
    /// Prowlarr's (its proxy or the global proxy not imported, or another proxy carrying it) is
    /// switched off and says why.
    #[test]
    fn proxies_imported_and_indexers_carried_as_in_prowlarr() {
        use crate::proxy::{Kind, Via};
        let def = summary();
        let planned = |b: &Backup| plan(b, |id| (id == "site").then(|| Arc::clone(&def)), 100_000);
        let mut b = backup();
        b.config = vec![
            ("proxyenabled".into(), "True".into()),
            ("proxytype".into(), "Socks5".into()),
            ("proxyhostname".into(), "10.0.0.9".into()),
            ("proxyport".into(), "1080".into()),
            ("proxyusername".into(), "gu".into()),
            ("proxypassword".into(), "gp".into()),
            ("proxybypassfilter".into(), "feed.example; *.lan".into()),
            ("certificatevalidation".into(), "Disabled".into()),
        ];
        b.proxies = vec![
            proxy(
                1,
                "P",
                "Http",
                json!({"host": "proxy.lan", "port": 3128, "username": "u", "password": "p"}),
                vec![1],
            ),
            proxy(2, "F", "FlareSolverr", json!({"host": "http://solver:8191/", "requestTimeout": 45}), vec![5]),
            proxy(
                4,
                "S4",
                "Socks4",
                json!({"host": "10.0.0.4", "port": "1081", "username": "id", "password": "nope"}),
                vec![],
            ),
        ];
        b.indexers[3].tags = vec![5];
        let p = planned(&b);
        assert_eq!(on(&p), [(1, true), (4, true), (6, true)], "{:#?}", p.notes);
        let global = p
            .settings
            .iter()
            .find(|(n, _)| *n == Name::GlobalProxy)
            .map(|(_, v)| crate::proxy::Global::from_text(v).expect("a proxy"));
        let global = global.expect("the global proxy imported");
        assert_eq!(
            (
                global.proxy.kind,
                global.proxy.host.as_str(),
                global.proxy.port,
                global.proxy.username.as_str(),
                global.proxy.password.as_str()
            ),
            (Kind::Socks5, "10.0.0.9", 1080, "gu", "gp")
        );
        assert_eq!(
            (global.bypass.clone(), global.bypass_local),
            (vec!["feed.example".to_string(), "*.lan".into()], true)
        );
        assert!(p.settings.contains(&(Name::CertificateValidation, "disabled".into())));
        let ids: Vec<(u32, &str, Vec<u32>)> = p.proxies.iter().map(|c| (c.id, c.via.word(), c.tags.clone())).collect();
        assert_eq!(
            ids,
            [(1, "http", vec![1]), (2, "flaresolverr", vec![]), (4, "socks4", vec![])],
            "tag 5 is not imported"
        );
        let http = p.proxies[0].via.proxy().expect("a proxy");
        assert_eq!(
            (http.host.as_str(), http.port, http.username.as_str(), http.password.as_str()),
            ("proxy.lan", 3128, "u", "p")
        );
        let solver = p.proxies[1].via.solver().expect("a solver");
        assert_eq!((solver.url.as_str(), solver.timeout.as_secs()), ("http://solver:8191/", 45));
        assert_eq!(
            p.proxies[2].via,
            Via::Proxy(crate::proxy::Proxy {
                kind: Kind::Socks4,
                host: "10.0.0.4".into(),
                port: 1081,
                username: "id".into(),
                password: String::new()
            })
        );
        assert!(
            notes_of(&p, "proxy 4 (S4)").iter().any(|(o, w)| *o == Outcome::Changed && w.contains("SOCKS4 has none"))
        );
        assert!(
            notes_of(&p, "proxy 2 (F)")
                .iter()
                .any(|(o, w)| *o == Outcome::Changed && w.contains("tag that is not imported"))
        );
        assert!(!p.notes.iter().any(|n| n.subject.starts_with("the global proxy")));
        b.config.push(("proxybypasslocaladdresses".into(), "False".into()));
        let g = planned(&b).settings.into_iter().find(|(n, _)| *n == Name::GlobalProxy).expect("global").1;
        assert!(
            !crate::proxy::Global::from_text(&g).expect("a proxy").bypass_local,
            "Prowlarr's proxybypasslocaladdresses taken"
        );

        let mut no_global = b.clone();
        no_global.config.retain(|(k, _)| k != "proxyhostname");
        let p = planned(&no_global);
        assert_eq!(
            on(&p),
            [(1, false), (4, false), (6, true)],
            "the global proxy not imported: those it carried off, P's feed on"
        );
        assert!(notes_of(&p, "the global proxy")[0].1.contains("switched off"));
        assert!(
            notes_of(&p, "indexer 1 (Site)").iter().any(|(_, w)| w.contains("the global proxy, which is not imported"))
        );
        no_global
            .config
            .iter_mut()
            .filter(|(k, _)| k == "proxybypassfilter")
            .for_each(|(_, v)| *v = "site.example,nzb.example".into());
        assert_eq!(
            on(&planned(&no_global)),
            [(1, true), (4, true), (6, true)],
            "on when its bypass list names the host"
        );

        let mut bad = b.clone();
        bad.proxies[0].settings = json!({"host": "http://proxy.lan", "port": 3128});
        let p = planned(&bad);
        assert_eq!(
            on(&p),
            [(1, true), (4, true), (6, false)],
            "P not imported: its feed off, FlareSolverr's indexer on"
        );
        assert!(notes_of(&p, "indexer 6 (Feed)").iter().any(|(_, w)| w.contains("the proxy P, which is not imported")));
        assert!(notes_of(&p, "proxy 1 (P)")[0].1.ends_with("imported switched off"));
        bad.proxies[1].settings = json!({"host": "solver:8191", "requestTimeout": 45});
        let p = planned(&bad);
        assert_eq!(on(&p)[1], (4, true), "a FlareSolverr not imported: its indexer on, asked without it");
        assert_eq!(notes_of(&p, "proxy 2 (F)")[0].0, Outcome::NotImported);
        bad.proxies = vec![proxy(1, "X", "Shadowsocks", json!({}), vec![1])];
        assert_eq!(on(&planned(&bad))[2], (6, false), "a proxy kind not known still carries what it shares a tag with");

        let mut other = b.clone();
        other.proxies[0].id = 5;
        other.proxies.push(proxy(3, "Q", "Socks5", json!({"host": "q.lan", "port": 1080}), vec![2]));
        let p = planned(&other);
        assert_eq!(on(&p)[2], (6, false), "Prowlarr's proxy chosen by a tag not imported: P would carry it instead");
        assert!(
            notes_of(&p, "indexer 6 (Feed)")
                .iter()
                .any(|(_, w)| w.contains("the proxy Q, which does not carry it in dredgr"))
        );
        let mut twice = b.clone();
        twice.proxies[2].name = "p".into();
        assert_eq!(
            planned(&twice).proxies.len(),
            2,
            "the second of two proxies of one name (letter case aside) not imported"
        );
    }
}
