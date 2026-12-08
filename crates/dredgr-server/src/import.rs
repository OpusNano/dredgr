//! A Prowlarr backup, read as data: the zip Prowlarr writes (System, Backup, or
//! its scheduled backups) holds `INFO` (its version), `config.xml` (the host settings) and
//! `prowlarr.db` (SQLite: everything else). Prowlarr's API cannot replace it: the API shows every
//! secret field as `********` (`verify/golden/<prowlarr>/import/api.json`), the backup has them.
//!
//! [`read`] takes every table apart into plain rows; what the importer makes of each
//! table and `config.xml` key, and what it reports as not imported, is [`TABLES`] and
//! [`CONFIG_XML`], checked against the recorded backup so that a Prowlarr version with a new
//! table fails a test instead of being skipped without a word. A Prowlarr on Postgres has no
//! `prowlarr.db` in its backup: refused with that reason.

pub mod apply;
pub mod plan;
pub mod zip;

use std::path::Path;

use serde_json::Value;

/// What the importer does with a table or setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Taken into dredgr.
    Imported,
    /// Not taken; the import report lists it when it holds anything.
    Reported,
    /// Prowlarr's own bookkeeping: nothing a user set.
    Ignored,
}

/// Every table of Prowlarr's database (2.7.0's migrations), with what the importer makes of it.
pub const TABLES: &[(&str, Use, &str)] = &[
    ("Indexers", Use::Imported, "indexers, with their ids, settings, credentials and options"),
    ("Applications", Use::Imported, "the apps and their sync settings"),
    ("ApplicationIndexerMapping", Use::Imported, "which app entry is which indexer's: the sync's known pairs"),
    ("AppSyncProfiles", Use::Imported, "sync profiles, with their ids"),
    ("Tags", Use::Imported, "tags, with their ids"),
    ("IndexerProxies", Use::Imported, "indexer proxies and FlareSolverr, with their ids and tags"),
    (
        "Config",
        Use::Imported,
        "the global proxy, certificate validation, the days of history kept, the scheduled backups' interval and retention and the key of Prowlarr's download links; the rest is Prowlarr's own",
    ),
    ("History", Use::Imported, "the last day's queries and grabs, counted against the indexers' limits"),
    ("DownloadClients", Use::Reported, "download clients: dredgr hands grabs to the apps only"),
    (
        "Notifications",
        Use::Imported,
        "webhooks, with their ids and tags, for their health and grab events; other kinds and the events dredgr does not send are reported",
    ),
    (
        "Users",
        Use::Imported,
        "the web interface's user and its PBKDF2 password hash, rehashed at its first sign-in; an unsalted legacy hash is not taken",
    ),
    ("CustomFilters", Use::Reported, "filters saved in Prowlarr's web interface"),
    (
        "IndexerStatus",
        Use::Imported,
        "definition indexers' login sessions while unexpired; failures not: dredgr starts without back-off",
    ),
    ("ApplicationStatus", Use::Ignored, "the apps' failures: each app is tested at the first sync"),
    ("DownloadClientStatus", Use::Ignored, "download clients' failures"),
    ("NotificationStatus", Use::Ignored, "notifications' failures"),
    ("Commands", Use::Ignored, "Prowlarr's task queue"),
    ("ScheduledTasks", Use::Ignored, "Prowlarr's schedule"),
    ("IndexerDefinitionVersions", Use::Ignored, "Prowlarr's definition updates"),
    ("VersionInfo", Use::Ignored, "Prowlarr's database migrations"),
    ("sqlite_sequence", Use::Ignored, "SQLite's own"),
];

/// Every `config.xml` setting Prowlarr writes, with what the importer makes of it.
pub const CONFIG_XML: &[(&str, Use, &str)] = &[
    ("ApiKey", Use::Imported, "dredgr's API key: the apps keep working"),
    ("Port", Use::Imported, "the port dredgr listens on"),
    ("BindAddress", Use::Imported, "the address dredgr listens on (* is every one)"),
    ("UrlBase", Use::Imported, "the URL base"),
    ("LogLevel", Use::Imported, "the log level (Prowlarr's default, debug, as dredgr's default)"),
    (
        "EnableSsl",
        Use::Reported,
        "dredgr serves plain HTTP only, by design: for HTTPS put a reverse proxy in front (install.md, \"HTTPS and reverse proxies\")",
    ),
    ("SslPort", Use::Reported, "the HTTPS port: in EnableSsl's note"),
    ("SslCertPath", Use::Reported, "the HTTPS certificate: in EnableSsl's note"),
    ("SslCertPassword", Use::Reported, "the HTTPS certificate's password: never shown, EnableSsl's note covers it"),
    ("AuthenticationMethod", Use::Imported, "the web interface's sign-in (Basic, no longer supported, becomes forms)"),
    (
        "AuthenticationEnabled",
        Use::Imported,
        "an older Prowlarr's sign-in switch: true becomes forms where AuthenticationMethod is not set",
    ),
    ("AuthenticationRequired", Use::Imported, "the web interface's sign-in for local addresses"),
    ("TrustedNetworks", Use::Reported, "networks let in without signing in"),
    (
        "AllowedHosts",
        Use::Imported,
        "host names the rule for local addresses takes besides localhost (IP addresses are always taken)",
    ),
    ("InstanceName", Use::Ignored, "the name Prowlarr's web interface shows"),
    ("Branch", Use::Ignored, "Prowlarr's update channel"),
    ("LaunchBrowser", Use::Ignored, "whether Prowlarr opens a browser at start"),
];

/// Why a backup could not be read.
#[derive(Debug)]
pub struct ImportError(pub String);

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<zip::ZipError> for ImportError {
    fn from(e: zip::ZipError) -> Self {
        ImportError(e.to_string())
    }
}

impl From<rusqlite::Error> for ImportError {
    fn from(e: rusqlite::Error) -> Self {
        ImportError(format!("Prowlarr's database: {e}"))
    }
}

/// A row of `Indexers`.
#[derive(Clone, Debug, PartialEq)]
pub struct Indexer {
    pub id: u32,
    pub name: String,
    /// `Cardigann` (a definition: `settings.definitionFile`), `Torznab`, `Newznab`, or a
    /// tracker's own implementation (`FileList`, ...).
    pub implementation: String,
    pub config_contract: String,
    /// The settings as Prowlarr keeps them: camel-case names, nested (`baseSettings.queryLimit`);
    /// a definition's own settings under `extraFieldData`, a select as its option's index.
    pub settings: Value,
    pub enable: bool,
    pub priority: i64,
    /// The sync profile's id.
    pub app_profile_id: u32,
    pub tags: Vec<u32>,
    pub redirect: bool,
    /// 0: none.
    pub download_client_id: u32,
    /// Unix seconds.
    pub added: Option<i64>,
}

/// A row of `Applications`.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub id: u32,
    pub name: String,
    /// `Sonarr`, `Radarr`, `Lidarr`, `Readarr`, `Whisparr`, `LazyLibrarian`, `Mylar`.
    pub implementation: String,
    pub config_contract: String,
    /// `prowlarrUrl`, `baseUrl`, `apiKey`, `syncCategories`, ...
    pub settings: Value,
    /// 0 disabled, 1 add and remove only, 2 full sync.
    pub sync_level: u8,
    pub tags: Vec<u32>,
}

/// A row of `ApplicationIndexerMapping`: the app's own id for an indexer's entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub indexer_id: u32,
    pub app_id: u32,
    pub remote_indexer_id: u32,
    pub remote_indexer_name: Option<String>,
}

/// A row of `AppSyncProfiles`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncProfile {
    pub id: u32,
    pub name: String,
    pub enable_rss: bool,
    pub enable_interactive_search: bool,
    pub enable_automatic_search: bool,
    pub minimum_seeders: i64,
}

/// A row of `IndexerProxies`.
#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    pub id: u32,
    pub name: String,
    /// `Http`, `Socks4`, `Socks5`, `FlareSolverr`.
    pub implementation: String,
    pub settings: Value,
    pub tags: Vec<u32>,
}

/// A row of `History`, without its data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub indexer_id: u32,
    /// Unix seconds.
    pub at: i64,
    /// Observed (`compare backup`): 1 a grab, 2 a query, 3 an app's query without terms (RSS).
    pub kind: i64,
    pub successful: bool,
}

/// A row of `Notifications`.
#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub id: u32,
    pub name: String,
    /// `Webhook`, `Discord`, `Telegram`, `Email`, ...
    pub implementation: String,
    /// A webhook's: `url`, `method` (1 POST, 2 PUT), `username`, `password`.
    pub settings: Value,
    pub on_health_issue: bool,
    pub include_health_warnings: bool,
    pub on_health_restored: bool,
    pub on_grab: bool,
    pub on_application_update: bool,
    /// Its tags: with any, Prowlarr sends it only the grabs of indexers sharing one.
    pub tags: Vec<u32>,
}

/// The session cookies of a row of `IndexerStatus`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub indexer_id: u32,
    /// `Cookies` (a JSON object, name to value), by name; values that are not
    /// text are left out.
    pub cookies: Vec<(String, String)>,
    /// `CookiesExpirationDate`, unix seconds.
    pub expires: Option<i64>,
}

/// The `Users` row: the web interface's one user. Its `Debug` shows the username only.
#[derive(Clone, PartialEq, Eq)]
pub struct User {
    pub username: String,
    /// `Password`: the PBKDF2-HMAC-SHA512 output in standard base64, or an older Prowlarr's
    /// unsalted SHA-256 (no `salt`).
    pub password: String,
    /// `Salt`, standard base64; `None` in a legacy row.
    pub salt: Option<String>,
    pub iterations: Option<i64>,
}

impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("User").field("username", &self.username).finish_non_exhaustive()
    }
}

/// A Prowlarr backup taken apart.
#[derive(Clone, Debug, Default)]
pub struct Backup {
    /// `INFO`'s first line, such as `v2.7.0.5723`.
    pub version: String,
    /// `config.xml`'s settings in their order, names as written.
    pub config_xml: Vec<(String, String)>,
    /// Every table of the database and its rows, in name order.
    pub tables: Vec<(String, u64)>,
    /// The `Config` table: lower-case keys.
    pub config: Vec<(String, String)>,
    pub indexers: Vec<Indexer>,
    pub apps: Vec<App>,
    pub mappings: Vec<Mapping>,
    pub sync_profiles: Vec<SyncProfile>,
    pub tags: Vec<(u32, String)>,
    pub proxies: Vec<Proxy>,
    pub history: Vec<Event>,
    /// `IndexerStatus` rows that hold cookies.
    pub sessions: Vec<Session>,
    pub notifications: Vec<Notification>,
    /// The `Users` row (the first by id; Prowlarr keeps one).
    pub user: Option<User>,
}

/// The largest database read out of a backup: one with a long history.
const LIMIT: usize = 1 << 30;

/// The largest `config.xml` or `INFO` read out of a backup (Prowlarr writes a few hundred bytes
/// of each), so a small archive cannot unpack them to a gigabyte.
const SMALL: usize = 16 << 20;

/// Read a backup (the zip's bytes). The database is written to `scratch` (a file path, replaced,
/// removed afterwards) for SQLite to open.
pub fn read(backup: &[u8], scratch: &Path) -> Result<Backup, ImportError> {
    let entries = zip::entries(backup)?;
    let file = |name: &str| -> Result<Option<Vec<u8>>, ImportError> {
        let limit = if name == "prowlarr.db" { LIMIT } else { SMALL };
        entries.iter().find(|e| e.name == name).map(|e| zip::read(backup, e, limit)).transpose().map_err(Into::into)
    };
    let Some(config_xml) = file("config.xml")? else {
        return Err(ImportError("no config.xml in the archive: not a Prowlarr backup".into()));
    };
    let Some(db) = file("prowlarr.db")? else {
        return Err(ImportError(
            "no prowlarr.db in the archive: a Prowlarr on Postgres keeps its data there, which a backup does not hold"
                .into(),
        ));
    };
    let version = file("INFO")?
        .map(|i| String::from_utf8_lossy(&i).lines().next().unwrap_or("").trim().to_string())
        .unwrap_or_default();
    let mut out = Backup { version, config_xml: read_config_xml(&config_xml)?, ..Backup::default() };
    let mut db = db;
    as_rollback_journal(&mut db);
    let _ = std::fs::remove_file(scratch);
    std::fs::write(scratch, &db).map_err(|e| ImportError(format!("writing {}: {e}", scratch.display())))?;
    let read = read_db(scratch, &mut out);
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut p = scratch.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(p);
    }
    read?;
    Ok(out)
}

fn read_config_xml(bytes: &[u8]) -> Result<Vec<(String, String)>, ImportError> {
    let text = String::from_utf8_lossy(bytes);
    let doc = dredgr_engine::html::Document::parse_xml(text.trim_start_matches('\u{feff}'))
        .map_err(|e| ImportError(format!("config.xml: {e}")))?;
    let root = doc.root_element().ok_or_else(|| ImportError("config.xml: no root element".into()))?;
    // The reader keeps names in lower case: Prowlarr's spelling from the table where known.
    Ok(doc
        .element_children(root)
        .map(|e| {
            let name = doc.name(e);
            let spelt = CONFIG_XML
                .iter()
                .find(|(k, _, _)| k.eq_ignore_ascii_case(name))
                .map_or_else(|| name.to_string(), |(k, _, _)| (*k).to_string());
            (spelt, doc.text(e))
        })
        .collect())
}

fn json(text: Option<String>) -> Value {
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

fn ids(text: Option<String>) -> Vec<u32> {
    json(text)
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok())).collect())
        .unwrap_or_default()
}

/// Prowlarr's dates (`2026-11-17 02:05:21.6133465Z`, UTC) as unix seconds.
pub fn unix_seconds(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> { std::str::from_utf8(b.get(r)?).ok()?.parse().ok() };
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b' ' | b'T') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, s) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(dredgr_engine::date::days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s)
}

/// Mark a database file in WAL mode as in rollback-journal mode (header bytes 18 and 19, the
/// file format's write and read versions: 2 for WAL, 1 for legacy): SQLite opens a WAL database
/// read-only only beside its `-shm` file, which a backup does not hold. Without a `-wal` file
/// the two modes read the same pages. Anything that is not a SQLite header is left alone.
fn as_rollback_journal(db: &mut [u8]) {
    if db.len() >= 100 && db.starts_with(b"SQLite format 3\0") && db[18] == 2 && db[19] == 2 {
        db[18] = 1;
        db[19] = 1;
    }
}

/// The scratch copy opened read-only, with SQLite's defensive mode on and its schema untrusted
/// (views and triggers may call only the functions SQLite marks harmless): the file came from an
/// upload.
fn open_untrusted(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    use rusqlite::config::DbConfig;
    let conn = crate::os::open_sqlite_read_only(path)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    Ok(conn)
}

fn read_db(path: &Path, out: &mut Backup) -> Result<(), ImportError> {
    let conn = open_untrusted(path)?;
    let names: Vec<String> = {
        let mut st = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    if !names.iter().any(|n| n == "Indexers") {
        return Err(ImportError("prowlarr.db has no Indexers table: not Prowlarr's database".into()));
    }
    for n in &names {
        let rows: i64 =
            conn.query_row(&format!("SELECT count(*) FROM \"{}\"", n.replace('"', "\"\"")), [], |r| r.get(0))?;
        out.tables.push((n.clone(), rows as u64));
    }
    let has = |t: &str| names.iter().any(|n| n == t);
    let id = |v: i64| u32::try_from(v).unwrap_or(0);

    let mut st = conn.prepare("SELECT Id, Name, Implementation, Settings, ConfigContract, Enable, Priority, Added, Redirect, AppProfileId, Tags, DownloadClientId FROM Indexers ORDER BY Id")?;
    out.indexers = st
        .query_map([], |r| {
            Ok(Indexer {
                id: id(r.get(0)?),
                name: r.get(1)?,
                implementation: r.get(2)?,
                settings: json(r.get(3)?),
                config_contract: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                enable: r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                priority: r.get::<_, Option<i64>>(6)?.unwrap_or(25),
                added: r.get::<_, Option<String>>(7)?.as_deref().and_then(unix_seconds),
                redirect: r.get::<_, Option<bool>>(8)?.unwrap_or(false),
                app_profile_id: id(r.get::<_, Option<i64>>(9)?.unwrap_or(0)),
                tags: ids(r.get(10)?),
                download_client_id: id(r.get::<_, Option<i64>>(11)?.unwrap_or(0)),
            })
        })?
        .collect::<Result<_, _>>()?;
    if has("Applications") {
        let mut st = conn.prepare(
            "SELECT Id, Name, Implementation, Settings, ConfigContract, SyncLevel, Tags FROM Applications ORDER BY Id",
        )?;
        out.apps = st
            .query_map([], |r| {
                Ok(App {
                    id: id(r.get(0)?),
                    name: r.get(1)?,
                    implementation: r.get(2)?,
                    settings: json(r.get(3)?),
                    config_contract: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    sync_level: u8::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
                    tags: ids(r.get(6)?),
                })
            })?
            .collect::<Result<_, _>>()?;
    }
    if has("ApplicationIndexerMapping") {
        let mut st = conn.prepare(
            "SELECT IndexerId, AppId, RemoteIndexerId, RemoteIndexerName FROM ApplicationIndexerMapping ORDER BY Id",
        )?;
        out.mappings = st
            .query_map([], |r| {
                Ok(Mapping {
                    indexer_id: id(r.get(0)?),
                    app_id: id(r.get(1)?),
                    remote_indexer_id: id(r.get(2)?),
                    remote_indexer_name: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
    }
    if has("AppSyncProfiles") {
        let mut st = conn.prepare("SELECT Id, Name, EnableRss, EnableInteractiveSearch, EnableAutomaticSearch, MinimumSeeders FROM AppSyncProfiles ORDER BY Id")?;
        out.sync_profiles = st
            .query_map([], |r| {
                Ok(SyncProfile {
                    id: id(r.get(0)?),
                    name: r.get(1)?,
                    enable_rss: r.get(2)?,
                    enable_interactive_search: r.get(3)?,
                    enable_automatic_search: r.get(4)?,
                    minimum_seeders: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
    }
    if has("Tags") {
        let mut st = conn.prepare("SELECT Id, Label FROM Tags ORDER BY Id")?;
        out.tags = st.query_map([], |r| Ok((id(r.get(0)?), r.get(1)?)))?.collect::<Result<_, _>>()?;
    }
    if has("IndexerProxies") {
        let mut st = conn.prepare("SELECT Id, Name, Implementation, Settings, Tags FROM IndexerProxies ORDER BY Id")?;
        out.proxies = st
            .query_map([], |r| {
                Ok(Proxy {
                    id: id(r.get(0)?),
                    name: r.get(1)?,
                    implementation: r.get(2)?,
                    settings: json(r.get(3)?),
                    tags: ids(r.get(4)?),
                })
            })?
            .collect::<Result<_, _>>()?;
    }
    if has("Config") {
        let mut st = conn.prepare("SELECT Key, Value FROM Config ORDER BY Id")?;
        out.config = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?.to_ascii_lowercase(), r.get::<_, Option<String>>(1)?.unwrap_or_default()))
            })?
            .collect::<Result<_, _>>()?;
    }
    if has("History") {
        let mut st = conn.prepare("SELECT IndexerId, Date, EventType, Successful FROM History ORDER BY Id")?;
        let rows = st.query_map([], |r| {
            Ok((
                id(r.get(0)?),
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<bool>>(3)?.unwrap_or(false),
            ))
        })?;
        for row in rows {
            let (indexer_id, date, kind, successful) = row?;
            if let Some(at) = date.as_deref().and_then(unix_seconds) {
                out.history.push(Event { indexer_id, at, kind, successful });
            }
        }
    }
    // A version whose table lacks these columns (they came with Prowlarr's later migrations)
    // reads none: the plan reports the rows as not read.
    if has("Notifications")
        && let Ok(mut st) = conn.prepare("SELECT Id, Name, Implementation, Settings, OnHealthIssue, IncludeHealthWarnings, OnHealthRestored, OnGrab, OnApplicationUpdate, Tags FROM Notifications ORDER BY Id")
    {
        out.notifications = st
            .query_map([], |r| {
                let flag = |i: usize| -> rusqlite::Result<bool> { Ok(r.get::<_, Option<bool>>(i)?.unwrap_or(false)) };
                Ok(Notification {
                    id: id(r.get(0)?),
                    name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    implementation: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    settings: json(r.get(3)?),
                    on_health_issue: flag(4)?,
                    include_health_warnings: flag(5)?,
                    on_health_restored: flag(6)?,
                    on_grab: flag(7)?,
                    on_application_update: flag(8)?,
                    tags: ids(r.get(9)?),
                })
            })?
            .collect::<Result<_, _>>()?;
    }
    // Sessions are a saving, not something the user set: a version whose table lacks these
    // columns imports without them.
    if has("IndexerStatus")
        && let Ok(mut st) =
            conn.prepare("SELECT ProviderId, Cookies, CookiesExpirationDate FROM IndexerStatus ORDER BY ProviderId")
    {
        let rows =
            st.query_map([], |r| Ok((id(r.get(0)?), r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))?;
        for row in rows {
            let (indexer_id, cookies, expires) = row?;
            let cookies = cookie_pairs(&json(cookies));
            if !cookies.is_empty() {
                out.sessions.push(Session { indexer_id, cookies, expires: expires.as_deref().and_then(unix_seconds) });
            }
        }
    }
    // An older Prowlarr's table has no `Salt` and `Iterations`: its row is the legacy hash.
    if has("Users") {
        let mut st = conn
            .prepare("SELECT Username, Password, Salt, Iterations FROM Users ORDER BY Id LIMIT 1")
            .or_else(|_| conn.prepare("SELECT Username, Password, NULL, NULL FROM Users ORDER BY Id LIMIT 1"))?;
        out.user = st
            .query_map([], |r| {
                Ok(User {
                    username: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    password: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    salt: r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty()),
                    iterations: r.get(3)?,
                })
            })?
            .next()
            .transpose()?;
    }
    Ok(())
}

/// Prowlarr's `Cookies` object as name and value pairs; what is not text is left out.
fn cookie_pairs(v: &Value) -> Vec<(String, String)> {
    v.as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .filter(|(k, _)| !k.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database in WAL mode (as Prowlarr keeps its own) imports with no side files beside it,
    /// opened read-only, defensive and with its schema untrusted, and the scratch copy is gone.
    #[test]
    fn a_wal_database_is_read_read_only() {
        let d = std::env::temp_dir().join(format!("dredgr-import-wal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        let made = d.join("made.db");
        let c = rusqlite::Connection::open(&made).expect("open");
        let mode: String = c.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).expect("wal");
        assert_eq!(mode, "wal");
        c.execute_batch("CREATE TABLE Indexers (Id INTEGER PRIMARY KEY, Name, Implementation, Settings, ConfigContract, Enable, Priority, Added, Redirect, AppProfileId, Tags, DownloadClientId); CREATE TABLE t (x);")
            .expect("tables");
        drop(c);
        let db = std::fs::read(&made).expect("db");
        assert_eq!((db[18], db[19]), (2, 2), "the file says WAL");

        let scratch = d.join("scratch.db");
        let mut copy = db.clone();
        as_rollback_journal(&mut copy);
        assert_eq!((copy[18], copy[19]), (1, 1));
        assert_eq!(copy[..18], db[..18]);
        assert_eq!(copy[20..], db[20..]);
        std::fs::write(&scratch, &copy).expect("copy");
        let conn = open_untrusted(&scratch).expect("opened");
        assert!(conn.execute_batch("INSERT INTO t VALUES (1)").is_err(), "read-only");
        use rusqlite::config::DbConfig;
        assert!(conn.db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE).expect("defensive"));
        assert!(!conn.db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA).expect("trusted schema"));
        drop(conn);

        let backup = zip::tests::archive(&[("config.xml", &b"<Config/>"[..]), ("prowlarr.db", &db[..])]);
        read(&backup, &scratch).expect("imported");
        let left: Vec<_> = std::fs::read_dir(&d).expect("list").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(left, ["made.db"], "the scratch copy and its side files removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dates_as_prowlarr_writes_them() {
        assert_eq!(unix_seconds("2026-11-17 02:05:21.6133465Z"), Some(1_794_881_121));
        assert_eq!(unix_seconds("1970-01-01 00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2026-11-17T02:05:21Z"), Some(1_794_881_121));
        assert_eq!(unix_seconds("2026-13-17 02:05:21Z"), None);
        assert_eq!(unix_seconds("yesterday"), None);
    }

    /// `Cookies` as Prowlarr writes it (arr captcha's backup: an indented object).
    #[test]
    fn cookies_as_prowlarr_writes_them() {
        let read = |t: &str| cookie_pairs(&json(Some(t.into())));
        assert_eq!(read("{\n  \"accsid\": \"cap1\"\n}"), [("accsid".to_string(), "cap1".to_string())]);
        assert_eq!(
            read("{\"a\": \"1\", \"n\": 2, \"\": \"x\", \"b\": \"\"}"),
            [("a".to_string(), "1".to_string()), ("b".to_string(), String::new())]
        );
        assert!(read("{}").is_empty() && read("[]").is_empty() && read("not json").is_empty());
    }

    #[test]
    fn refuses_what_is_not_a_backup() {
        let scratch = std::env::temp_dir().join(format!("dredgr-import-refuse-{}.db", std::process::id()));
        let only_info = zip::tests::stored("INFO", b"v2.7.0.5723\n");
        assert!(read(&only_info, &scratch).unwrap_err().0.contains("config.xml"));
        let postgres = zip::tests::stored("config.xml", b"<Config><ApiKey>k</ApiKey></Config>");
        assert!(read(&postgres, &scratch).unwrap_err().0.contains("Postgres"));
        assert!(read(b"not a zip", &scratch).is_err());
    }

    /// `config.xml` and `INFO` are read only up to [`SMALL`] bytes each.
    #[test]
    fn small_files_unpack_to_at_most_small() {
        let scratch = std::env::temp_dir().join(format!("dredgr-import-small-{}.db", std::process::id()));
        let huge = vec![b' '; SMALL + 1];
        let config = zip::tests::archive(&[("config.xml", &huge[..])]);
        let why = read(&config, &scratch).unwrap_err().0;
        assert!(why.contains(&format!("config.xml: {} bytes, more than the {SMALL} allowed", SMALL + 1)), "{why}");
        let info = zip::tests::archive(&[("config.xml", &b"<Config/>"[..]), ("prowlarr.db", b""), ("INFO", &huge[..])]);
        let why = read(&info, &scratch).unwrap_err().0;
        assert!(why.contains(&format!("INFO: {} bytes", SMALL + 1)), "{why}");
    }
}
