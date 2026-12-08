//! Service configuration, read once at start.
//!
//! One JSON file holds the service settings and, optionally, indexers. Over the file's settings
//! and data directory, `DREDGR_*` environment variables, and over those command-line flags
//! ([`Launch`]); the file is optional when they give what is needed, as in a container. A
//! setting none of them sets may be set through the API (kept in the store); one they set is
//! fixed (`crate::settings`). The indexers live in the store: those the file lists are written
//! to it at each start and the file stays their authority (`store::indexers`); the bench, the
//! comparison harness and the tests configure dredgr this way.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;

use crate::settings::Name;

/// What dredgr was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Serve,
    /// `dredgr import <prowlarr-backup.zip>`.
    Import(PathBuf),
    /// `dredgr restore <dredgr-backup.zip>`.
    Restore(PathBuf),
    /// `dredgr service`: as a Windows service, started by the service manager.
    #[cfg(windows)]
    Service,
    /// `dredgr --version`.
    Version,
    /// `dredgr --help` or `-h`: the usage on stdout, exit 0.
    Help,
}

/// What the command line and the environment give at start: the config file,
/// the data directory, the API key and the service settings, each over the config file's;
/// a flag over a variable. A restart (`main::restart`) runs with the same arguments and
/// environment, so a restore checks against this as the next start will read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// `--config`, else `DREDGR_CONFIG`; none: no config file.
    pub config: Option<PathBuf>,
    /// `--data-dir`, else `DREDGR_DATA_DIR`, over the file's `data_dir`.
    pub data_dir: Option<PathBuf>,
    /// `DREDGR_API_KEY`, over the file's `api_key`. Not taken as a flag: any user of the
    /// machine can read a process's command line.
    pub api_key: Option<Secret>,
    /// The settings given, the variables' first, then the flags' (a later one wins).
    pub given: Vec<(Name, String, crate::settings::Source)>,
    /// `DREDGR_*` variables that are no setting (a misspelt name), for a warning at start.
    pub ignored: Vec<String>,
}

/// A text never shown by `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(SET)
    }
}

/// The `DREDGR_*` variables of dredgr's own tools (the rig, the bench, the tests), which a
/// dredgr they start inherits: not settings, and not warned of.
const TOOLS: [&str; 4] = ["DREDGR_CONTAINED", "DREDGR_BIN", "DREDGR_QUIET_HELD", "DREDGR_WRITE_OPENAPI"];

impl Launch {
    /// Read the arguments (after the program's name) and the environment. Flags take their
    /// value as the next argument or after `=` (`--url-base=` for an empty one); each at most
    /// once. A setting's value is checked later, with the file's ([`ServiceConfig::assemble`]).
    pub fn read(
        args: impl IntoIterator<Item = OsString>,
        env: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<(Command, Launch), String> {
        use crate::settings::Source;
        let mut launch = Launch::default();
        let mut env_settings = Vec::new();
        for (key, value) in env {
            let Some(key) = key.to_str() else { continue };
            if !key.starts_with("DREDGR_") || TOOLS.contains(&key) {
                continue;
            }
            let text = || value.to_str().map(str::to_string).ok_or_else(|| format!("{key} is not UTF-8 text"));
            match key {
                "DREDGR_CONFIG" => launch.config = Some(path(key, text()?)?),
                "DREDGR_DATA_DIR" => launch.data_dir = Some(path(key, text()?)?),
                "DREDGR_API_KEY" => {
                    // Empty counts as not given: container managers pass an optional
                    // variable left blank as `-e DREDGR_API_KEY=` (Unraid's template does), and
                    // the key then comes from the file or an imported backup; with neither,
                    // the start fails saying so.
                    let k = text()?;
                    if !k.trim().is_empty() {
                        launch.api_key = Some(Secret(k));
                    }
                }
                _ => match Name::ALL.into_iter().find(|n| n.env_key() == key) {
                    Some(name) => env_settings.push((name, text()?, Source::Environment)),
                    None => launch.ignored.push(key.to_string()),
                },
            }
        }
        env_settings.sort_by_key(|(n, _, _)| *n as usize);
        launch.ignored.sort();
        launch.given = env_settings;

        let mut command = Command::Serve;
        let mut seen: Vec<String> = Vec::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let arg = arg.into_string().map_err(|a| format!("{a:?} is not UTF-8 text"))?;
            let (flag, inline) = match arg.split_once('=') {
                Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
                _ => (arg.clone(), None),
            };
            let mut value = || -> Result<String, String> {
                match inline.clone() {
                    Some(v) => Ok(v),
                    None => args
                        .next()
                        .ok_or_else(|| format!("{flag} needs a value"))?
                        .into_string()
                        .map_err(|a| format!("{flag} {a:?} is not UTF-8 text")),
                }
            };
            if flag.starts_with("--") {
                if seen.contains(&flag) {
                    return Err(format!("{flag} is given twice"));
                }
                seen.push(flag.clone());
            }
            match flag.as_str() {
                "--version" if inline.is_none() => command = Command::Version,
                "--help" | "-h" if inline.is_none() => command = Command::Help,
                "--config" => launch.config = Some(path(&flag, value()?)?),
                "--data-dir" => launch.data_dir = Some(path(&flag, value()?)?),
                "--api-key" => return Err("the API key is not taken as a flag (every user of this machine can read a process's command line): set DREDGR_API_KEY or api_key in the config file".into()),
                #[cfg(windows)]
                "service" if command == Command::Serve => command = Command::Service,
                "import" | "restore" if command == Command::Serve => {
                    let file = PathBuf::from(value()?);
                    command = if flag == "import" { Command::Import(file) } else { Command::Restore(file) };
                }
                f => {
                    let Some(name) = Name::ALL.into_iter().find(|n| n.flag() == f) else {
                        return Err(format!("{arg:?} is not a command or flag dredgr takes"));
                    };
                    let text = value()?;
                    if name == Name::GlobalProxy
                        && crate::proxy::Global::from_text(&text).is_ok_and(|g| !g.proxy.password.is_empty())
                    {
                        return Err("--global-proxy holds a password, which every user of this machine could read in the command line: set it in DREDGR_GLOBAL_PROXY or the config file".into());
                    }
                    launch.given.push((name, text, Source::Flag));
                }
            }
        }
        Ok((command, launch))
    }
}

/// A path given at start: not empty.
fn path(given_as: &str, text: String) -> Result<PathBuf, String> {
    if text.is_empty() {
        return Err(format!("{given_as} is empty"));
    }
    Ok(PathBuf::from(text))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// Address and port to listen on; Prowlarr's port by default, so apps need no change.
    #[serde(default)]
    pub listen: Option<SocketAddr>,
    /// The API key the apps send (`apikey=` or `X-Api-Key`). Left out: the one an import of a
    /// Prowlarr backup stored; one of the two is needed.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Where dredgr keeps its state: the store, the download-link key. Left out of the file:
    /// `DREDGR_DATA_DIR` or `--data-dir` give it (one of the three is needed).
    #[serde(default)]
    pub data_dir: PathBuf,
    /// A path prefix when dredgr sits behind a reverse proxy under a sub-path (`/dredgr`).
    #[serde(default)]
    pub url_base: Option<String>,
    /// How long a feed request may take before dredgr answers with a failure.
    #[serde(default)]
    pub deadline_s: Option<u64>,
    /// Which sites' certificates are checked (Prowlarr's setting and values: `enabled`, the
    /// default; `disabledForLocalAddresses`; `disabled`). Sites addressed as this machine
    /// (`localhost`, `127.0.0.1`, `[::1]`) are not checked under any.
    #[serde(default)]
    pub certificate_validation: Option<crate::tls::Validation>,
    /// Folders of definition files the API offers, after `definitions/custom` in the data
    /// directory, which comes first (a definition in an earlier folder hides one of the same
    /// name in a later one). Relative paths are relative to this file.
    #[serde(default)]
    pub definitions: Vec<PathBuf>,
    #[serde(default)]
    pub indexers: Vec<IndexerConfig>,
    /// Proxies to reach sites through, each naming the file's indexers it
    /// carries; written to the store at each start like the indexers, and changed only here.
    #[serde(default)]
    pub proxies: Vec<ProxyConfig>,
    /// The global proxy, carrying the requests of indexers without a proxy of
    /// their own: `{"kind": "http", "host": "proxy.lan", "port": 3128, "username": "",
    /// "password": "", "bypass": ["*.example.org"], "bypass_local": true}` (`crate::proxy::Global`;
    /// checked by `crate::settings`). Left out: none, or the one set through the API.
    #[serde(default)]
    pub global_proxy: Option<serde_json::Value>,
    /// Where definitions are downloaded from: a list of sources in order (`crate::upstream`), or
    /// one as a string (several apart by spaces); `""` or `[]`: none downloaded. Left out: the
    /// default, or the one set through the API.
    #[serde(default)]
    pub definitions_url: Option<serde_json::Value>,
    /// How many days of history are kept: 30 by default, 0 keeps everything. Left
    /// out: the default, or the one set through the API.
    #[serde(default)]
    pub history_days: Option<u32>,
    /// How much is logged: `error`, `warn`, `info` (the default) or `debug`.
    /// Left out: the default, or the one set through the API.
    #[serde(default)]
    pub log_level: Option<String>,
    /// Where scheduled backups are written: `""` is `backups` in the data directory, a
    /// relative path is relative to the data directory. Left out: the default, or the one set
    /// through the API.
    #[serde(default)]
    pub backup_folder: Option<String>,
    /// Days between scheduled backups, 7 by default; 0 makes none. Left out: the
    /// default, or the one set through the API.
    #[serde(default)]
    pub backup_interval_days: Option<u32>,
    /// Days a scheduled backup is kept, 28 by default. Left out: the default, or the one
    /// set through the API.
    #[serde(default)]
    pub backup_retention_days: Option<u32>,
    /// How the GUI signs in: `none` (the default), `forms` or `external`. Left
    /// out: the default, or the one set through the API.
    #[serde(default)]
    pub authentication_method: Option<String>,
    /// When the login is asked for: `enabled` (the default) or `disabledForLocalAddresses`.
    #[serde(default)]
    pub authentication_required: Option<String>,
    /// Host names a local request may name in `Host` and skip the login: `["nas.lan"]`.
    #[serde(default)]
    pub allowed_hosts: Option<Vec<String>>,
    /// Whether 100.64.0.0/10 counts as local, false by default.
    #[serde(default)]
    pub trust_cgnat_ip_addresses: Option<bool>,
    /// Whether Jackett's definitions that Prowlarr/Indexers' blocklist names are offered, false
    /// by default (the few `upstream::TAKEN_DESPITE_BLOCKLIST` names are offered either way).
    #[serde(default)]
    pub offer_blocklisted_definitions: Option<bool>,
    /// The settings the environment and the flags give over the file's ([`Launch`]).
    #[serde(skip)]
    pub given: Vec<(Name, String, crate::settings::Source)>,
    /// Whether `api_key` is `DREDGR_API_KEY`'s rather than the file's.
    #[serde(skip)]
    pub api_key_from_env: bool,
}

/// A proxy the config file lists. The API's proxies are bound by tags; the file's indexers
/// hold none, so a file's proxy names the indexers it carries. A FlareSolverr is one
/// `{"id": 1, "name": "fs", "kind": "flaresolverr", "url": "http://localhost:8191/",
/// "timeout": 60, "indexers": [4]}`.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyConfig {
    pub id: u32,
    pub name: String,
    /// `http`, `socks4`, `socks5` or `flaresolverr`.
    pub kind: ProxyKind,
    /// A proxy's: a name or an IP address (an IPv6 one without brackets).
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// A FlareSolverr's base URL (`v1` is called under it).
    #[serde(default)]
    pub url: String,
    /// How long a FlareSolverr may take to solve a challenge, in seconds (Prowlarr's
    /// `requestTimeout`; 60 when left out).
    #[serde(default)]
    pub timeout: Option<u64>,
    /// The ids of the file's indexers it carries (unless a proxy of lower id names them too).
    #[serde(default)]
    pub indexers: Vec<u32>,
}

/// What a file's proxy is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    Http,
    Socks4,
    Socks5,
    Flaresolverr,
}

impl ProxyConfig {
    pub fn configured(&self) -> crate::proxy::Configured {
        let mut indexers = self.indexers.clone();
        indexers.sort_unstable();
        indexers.dedup();
        let proxy = |kind| {
            crate::proxy::Via::Proxy(crate::proxy::Proxy {
                kind,
                host: self.host.clone(),
                port: self.port,
                username: self.username.clone(),
                password: self.password.clone(),
            })
        };
        let via = match self.kind {
            ProxyKind::Http => proxy(crate::proxy::Kind::Http),
            ProxyKind::Socks4 => proxy(crate::proxy::Kind::Socks4),
            ProxyKind::Socks5 => proxy(crate::proxy::Kind::Socks5),
            ProxyKind::Flaresolverr => crate::proxy::Via::Solver(crate::solver::Solver {
                url: self.url.clone(),
                timeout: self.timeout.map_or(crate::solver::DEFAULT_TIMEOUT, std::time::Duration::from_secs),
            }),
        };
        crate::proxy::Configured {
            id: self.id,
            name: self.name.trim().to_string(),
            via,
            tags: Vec::new(),
            indexers,
            source: Source::File,
        }
    }

    /// What its kind cannot take: a FlareSolverr has no host, port or credentials; a proxy no
    /// URL or timeout.
    fn stray(&self) -> Option<&'static str> {
        let solver = self.kind == ProxyKind::Flaresolverr;
        if solver && (!self.host.is_empty() || self.port != 0 || !self.username.is_empty() || !self.password.is_empty())
        {
            return Some("a FlareSolverr takes a url and a timeout, not a host, port, username or password");
        }
        if !solver && (!self.url.is_empty() || self.timeout.is_some()) {
            return Some("a proxy takes a host and a port, not a url or a timeout (those are a FlareSolverr's)");
        }
        None
    }
}

impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &(!self.password.is_empty()).then_some(SET))
            .field("url", &self.url)
            .field("timeout", &self.timeout)
            .field("indexers", &self.indexers)
            .finish()
    }
}

#[derive(Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexerConfig {
    pub id: u32,
    pub name: String,
    /// The definition's YAML file; or, for a site that speaks Torznab or Newznab itself,
    /// `torznab` or `newznab`; or `native` (exactly one of the four).
    #[serde(default)]
    pub definition: Option<PathBuf>,
    /// A Generic Torznab indexer: the site answers the Torznab API, so searches are passed
    /// through instead of run by a definition.
    #[serde(default)]
    pub torznab: Option<TorznabConfig>,
    /// A Generic Newznab indexer: the same for a Usenet site and its nzb files.
    #[serde(default)]
    pub newznab: Option<TorznabConfig>,
    /// A native tracker (`dredgr-native`): its id (`avistaz`), its settings in `settings`.
    #[serde(default)]
    pub native: Option<String>,
    /// The site address to use (one of the definition's `links`, or another mirror; for
    /// Torznab, the address the API path follows).
    pub base_url: String,
    /// Settings by name, as text (`true`/`false` for checkboxes, commas for multi-selects).
    #[serde(default)]
    pub settings: Vec<(String, String)>,
    /// A fixed limit in seconds on each request to the site, instead of the one learned from
    /// its answers; the service deadline still applies.
    #[serde(default)]
    pub request_timeout_s: Option<u64>,
    /// The tags the indexer holds (`store::tags`), by id, ascending, each once. Set through the
    /// API only: the config file's indexers hold none.
    #[serde(skip)]
    pub tags: Vec<u32>,
    /// The sync profile (`store::apps`) that says which of the apps' searches it serves. Set
    /// through the API only: the config file's indexers have the default.
    #[serde(skip, default = "default_sync_profile")]
    pub sync_profile: u32,
    /// The enable switch, the priority and the torrent options the apps are given.
    #[serde(default)]
    pub options: IndexerOptions,
    /// Where the indexer was made: the config file (its authority) or the API. Not read
    /// from the file: everything the file lists is the file's.
    #[serde(skip)]
    pub source: Source,
}

fn default_sync_profile() -> u32 {
    crate::store::apps::DEFAULT_PROFILE
}

/// An indexer's options besides the site's own (Prowlarr's `enable`, `priority` and torrent
/// settings): whether it is used, and what the apps are told about it when it is
/// synced to them. The torrent options are for torrent indexers only (a definition, Generic
/// Torznab); a Generic Newznab indexer leaves them unset.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexerOptions {
    /// Whether the indexer is used: a disabled one is not added to the apps, and the entries
    /// they hold for it are kept with their searches switched off (as Prowlarr's).
    #[serde(default = "yes")]
    pub enable: bool,
    /// Prowlarr's indexer priority, which the apps use to choose between equal releases: 1 (the
    /// first choice) to 50; 25 unless set.
    #[serde(default = "default_priority")]
    pub priority: u32,
    /// The fewest seeders a release must have for the apps to take it; unset: the sync
    /// profile's.
    #[serde(default)]
    pub minimum_seeders: Option<u32>,
    /// The ratio the download client should seed to; unset: the client's default.
    #[serde(default)]
    pub seed_ratio: Option<f64>,
    /// How long the download client should seed, in minutes; unset: the client's default.
    #[serde(default)]
    pub seed_time_minutes: Option<u32>,
    /// The same for season packs (Sonarr); unset: the client's default.
    #[serde(default)]
    pub pack_seed_time_minutes: Option<u32>,
    /// Whether a release's link is its magnet link when it has one, instead of the torrent
    /// file's download link (applied to the feed).
    #[serde(default)]
    pub prefer_magnet_url: bool,
    /// At most this many queries (searches of any kind, RSS and paging, failed ones too; not
    /// caps) in the last `limits_unit`; unset: no limit. Past it every feed request is answered
    /// 429 without asking the site (Prowlarr's).
    #[serde(default)]
    pub query_limit: Option<u32>,
    /// At most this many grabs (files and magnets) in the last `limits_unit`; unset: no limit.
    #[serde(default)]
    pub grab_limit: Option<u32>,
    /// The window both limits count back over from now: an hour or a day (Prowlarr's default).
    #[serde(default)]
    pub limits_unit: LimitsUnit,
    /// Whether a grab answers the app with a redirect to the site's own link instead of
    /// fetching the file through dredgr (Prowlarr's `redirect`). Unset: the kind's
    /// default, on for Newznab (and it cannot be off there: Prowlarr refuses it), off for the
    /// rest. Honoured where Prowlarr honours it (Generic Torznab and Newznab); a definition keeps
    /// it without effect, as Prowlarr's do.
    #[serde(default)]
    pub redirect: Option<bool>,
    /// The day the user's VIP (or other paid) standing at the site expires, `YYYY-MM-DD` in the
    /// host's zone: the health checks warn in the 7 days before and report it expired from
    /// that day on, as Prowlarr's. Unset: none. Searches are not changed by it.
    #[serde(default)]
    pub vip_expiration: Option<String>,
}

/// The window an indexer's query and grab limits count back over from now (rolling, not the
/// calendar hour or day; observed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitsUnit {
    Hour,
    #[default]
    Day,
}

impl LimitsUnit {
    /// The window's length in seconds.
    pub fn seconds(self) -> i64 {
        match self {
            LimitsUnit::Hour => 3600,
            LimitsUnit::Day => 86_400,
        }
    }

    /// The word the config file, the store and the API use.
    pub fn word(self) -> &'static str {
        match self {
            LimitsUnit::Hour => "hour",
            LimitsUnit::Day => "day",
        }
    }
}

fn yes() -> bool {
    true
}

/// Prowlarr's default indexer priority.
pub const DEFAULT_PRIORITY: u32 = 25;

fn default_priority() -> u32 {
    DEFAULT_PRIORITY
}

impl Default for IndexerOptions {
    fn default() -> IndexerOptions {
        IndexerOptions {
            enable: true,
            priority: DEFAULT_PRIORITY,
            minimum_seeders: None,
            seed_ratio: None,
            seed_time_minutes: None,
            pack_seed_time_minutes: None,
            prefer_magnet_url: false,
            query_limit: None,
            grab_limit: None,
            limits_unit: LimitsUnit::Day,
            redirect: None,
            vip_expiration: None,
        }
    }
}

/// The largest number the apps keep in their indexer entries' whole-number fields (.NET's
/// `int`).
const APP_INT_MAX: u32 = i32::MAX as u32;

impl IndexerOptions {
    /// Whether a grab is redirected to the site's link, for an indexer of the protocol given, if
    /// its kind honours the option: as set, else the kind's default (on for Usenet only).
    pub fn redirect_on(&self, usenet: bool) -> bool {
        self.redirect.unwrap_or(usenet)
    }

    /// Whether any torrent option is set.
    pub fn has_torrent_options(&self) -> bool {
        self.minimum_seeders.is_some()
            || self.seed_ratio.is_some()
            || self.seed_time_minutes.is_some()
            || self.pack_seed_time_minutes.is_some()
            || self.prefer_magnet_url
    }

    /// What is wrong with these options for an indexer of the protocol given (`usenet`); None
    /// when they are fine. The ranges are the apps' (Sonarr's seed criteria warn at zero and
    /// below; unset means the download client's default) and Prowlarr's (priority 1 to 50).
    pub fn problem(&self, usenet: bool) -> Option<OptionProblem> {
        let p = |file, api, why| Some(OptionProblem { file, api, why });
        if !(1..=50).contains(&self.priority) {
            return p("priority", "priority", "give 1 (the first choice) to 50");
        }
        if usenet && self.has_torrent_options() {
            return p(
                "minimum_seeders, seed_ratio, seed_time_minutes, pack_seed_time_minutes, prefer_magnet_url",
                "torrent",
                "a Newznab indexer's releases are nzb files: these are for torrent indexers only; leave them out",
            );
        }
        if self.minimum_seeders.is_some_and(|n| n > APP_INT_MAX) {
            return p(
                "minimum_seeders",
                "torrent.minimumSeeders",
                "give 0 to 2147483647, or leave it out for the sync profile's",
            );
        }
        if self.seed_ratio.is_some_and(|r| !(r.is_finite() && r > 0.0 && r <= 1e9)) {
            return p(
                "seed_ratio",
                "torrent.seedRatio",
                "give a number above 0, or leave it out for the download client's default",
            );
        }
        if self.seed_time_minutes.is_some_and(|m| m == 0 || m > APP_INT_MAX) {
            return p(
                "seed_time_minutes",
                "torrent.seedTimeMinutes",
                "give 1 to 2147483647 minutes, or leave it out for the download client's default",
            );
        }
        if self.pack_seed_time_minutes.is_some_and(|m| m == 0 || m > APP_INT_MAX) {
            return p(
                "pack_seed_time_minutes",
                "torrent.packSeedTimeMinutes",
                "give 1 to 2147483647 minutes, or leave it out for the download client's default",
            );
        }
        // Prowlarr refuses 0 and below ("Should be greater than zero"); its field is an
        // `int`.
        if self.query_limit.is_some_and(|n| n == 0 || n > APP_INT_MAX) {
            return p(
                "query_limit",
                "queryLimit",
                "should be greater than zero (at most 2147483647); leave it out for no limit",
            );
        }
        if self.grab_limit.is_some_and(|n| n == 0 || n > APP_INT_MAX) {
            return p(
                "grab_limit",
                "grabLimit",
                "should be greater than zero (at most 2147483647); leave it out for no limit",
            );
        }
        // Prowlarr's rule and text: "Redirect must be enabled for Usenet indexers".
        if usenet && self.redirect == Some(false) {
            return p(
                "redirect",
                "redirect",
                "redirect must be enabled for Usenet indexers (a Newznab grab goes to the site's own link); give true or leave it out",
            );
        }
        if self.vip_expiration.as_deref().is_some_and(|d| vip_day(d).is_none()) {
            return p(
                "vip_expiration",
                "vipExpiration",
                "give the day the VIP expires as YYYY-MM-DD, or leave it out for none",
            );
        }
        None
    }
}

/// The day an [`IndexerOptions::vip_expiration`] names, in days since 1970-01-01: a calendar date
/// written `YYYY-MM-DD` (years 1000 to 9999), nothing else.
pub fn vip_day(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| text[r].parse::<u32>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let day = dredgr_engine::date::days_from_civil(i64::from(y), m, d);
    (y >= 1000 && (1..=12).contains(&m) && dredgr_engine::date::civil_from_days(day) == (i64::from(y), m, d))
        .then_some(day)
}

/// A value [`IndexerOptions`] cannot hold: its name in the config file and in the API, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionProblem {
    pub file: &'static str,
    pub api: &'static str,
    pub why: &'static str,
}

/// Where an indexer was made, which decides who may change it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// Listed in the config file, written to the store at each start; changed only there.
    #[default]
    File,
    /// Added through the API; the store's alone.
    Api,
}

/// A Generic Torznab or Newznab indexer's own settings (Prowlarr's names in brackets).
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TorznabConfig {
    /// The API's path after the base URL (`API Path`, `/api` by default).
    #[serde(default = "default_api_path")]
    pub api_path: String,
    /// The site's API key (`API Key`), if it wants one.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Raw text appended to every search URL, as written (`Additional Parameters`, `&a=b`).
    #[serde(default)]
    pub additional_parameters: Option<String>,
}

// Debug output never shows a secret: API keys and setting values are written as
// set or unset; setting names are kept.
const SET: &str = "<set>";

fn secret(v: &Option<String>) -> Option<&'static str> {
    v.as_ref().map(|_| SET)
}

impl std::fmt::Debug for ServiceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceConfig")
            .field("listen", &self.listen)
            .field("api_key", &secret(&self.api_key))
            .field("data_dir", &self.data_dir)
            .field("url_base", &self.url_base)
            .field("deadline_s", &self.deadline_s)
            .field("certificate_validation", &self.certificate_validation)
            .field("definitions", &self.definitions)
            .field("indexers", &self.indexers)
            .field("proxies", &self.proxies)
            .field("global_proxy", &self.global_proxy.as_ref().map(|_| SET))
            .field("definitions_url", &self.definitions_url)
            .field("history_days", &self.history_days)
            .field("log_level", &self.log_level)
            .field("backup_folder", &self.backup_folder)
            .field("backup_interval_days", &self.backup_interval_days)
            .field("backup_retention_days", &self.backup_retention_days)
            .field("authentication_method", &self.authentication_method)
            .field("authentication_required", &self.authentication_required)
            .field("allowed_hosts", &self.allowed_hosts)
            .field("trust_cgnat_ip_addresses", &self.trust_cgnat_ip_addresses)
            .field("offer_blocklisted_definitions", &self.offer_blocklisted_definitions)
            .field(
                "given",
                &self
                    .given
                    .iter()
                    .map(|(n, t, s)| (n, if *n == Name::GlobalProxy { SET } else { t.as_str() }, s))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl std::fmt::Debug for IndexerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let settings: Vec<(&str, &str)> = self.settings.iter().map(|(k, _)| (k.as_str(), SET)).collect();
        f.debug_struct("IndexerConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("definition", &self.definition)
            .field("torznab", &self.torznab)
            .field("newznab", &self.newznab)
            .field("native", &self.native)
            .field("base_url", &self.base_url)
            .field("settings", &settings)
            .field("request_timeout_s", &self.request_timeout_s)
            .field("tags", &self.tags)
            .field("sync_profile", &self.sync_profile)
            .field("options", &self.options)
            .field("source", &self.source)
            .finish()
    }
}

impl std::fmt::Debug for TorznabConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TorznabConfig")
            .field("api_path", &self.api_path)
            .field("api_key", &secret(&self.api_key))
            .field("additional_parameters", &self.additional_parameters)
            .finish()
    }
}

fn default_api_path() -> String {
    "/api".to_string()
}

impl IndexerConfig {
    /// A Generic Torznab or Newznab indexer's settings and which of the two it is.
    pub fn generic(&self) -> Option<(&TorznabConfig, dredgr_engine::newznab::Protocol)> {
        use dredgr_engine::newznab::Protocol;
        self.torznab
            .as_ref()
            .map(|t| (t, Protocol::Torrent))
            .or_else(|| self.newznab.as_ref().map(|n| (n, Protocol::Usenet)))
    }

    /// Whether the indexer's releases are nzb files: a Generic Newznab indexer, or a native
    /// tracker of Usenet's (NZBIndex).
    pub fn usenet(&self) -> bool {
        self.newznab.is_some() || self.native.as_deref().is_some_and(dredgr_native::usenet)
    }
}

impl ServiceConfig {
    pub fn load(path: &std::path::Path) -> Result<ServiceConfig, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut c: ServiceConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if c.api_key.as_ref().is_some_and(|k| k.trim().is_empty()) {
            return Err(format!("{}: api_key is empty", path.display()));
        }
        let mut ids: Vec<u32> = c.indexers.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        if let Some(w) = ids.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("{}: indexer id {} is used twice", path.display(), w[0]));
        }
        for i in &c.indexers {
            if [i.definition.is_some(), i.torznab.is_some(), i.newznab.is_some(), i.native.is_some()]
                .iter()
                .filter(|&&k| k)
                .count()
                != 1
            {
                return Err(format!(
                    "{}: indexer {} needs exactly one of a definition, torznab, newznab or native settings",
                    path.display(),
                    i.id
                ));
            }
            if let Some(n) = &i.native
                && let Err(e) = dredgr_native::Native::new(n, &i.base_url, &i.settings)
            {
                return Err(format!("{}: indexer {}: {e}", path.display(), i.id));
            }
            if let Some(p) = i.options.problem(i.newznab.is_some()) {
                return Err(format!("{}: indexer {} options ({}): {}", path.display(), i.id, p.file, p.why));
            }
            if i.native.is_some() && i.usenet() && i.options.has_torrent_options() {
                return Err(format!(
                    "{}: indexer {} options (minimum_seeders, seed_ratio, seed_time_minutes, pack_seed_time_minutes, prefer_magnet_url): a Usenet indexer's releases are nzb files: these are for torrent indexers only; leave them out",
                    path.display(),
                    i.id
                ));
            }
        }
        let mut ids: Vec<u32> = c.proxies.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        if let Some(w) = ids.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("{}: proxy id {} is used twice", path.display(), w[0]));
        }
        for (i, p) in c.proxies.iter().enumerate() {
            let at = |why: &dyn std::fmt::Display| format!("{}: proxy {}: {why}", path.display(), p.id);
            if p.id == 0 {
                return Err(at(&"ids start at 1"));
            }
            if p.name.trim().is_empty() || p.name.chars().any(char::is_control) {
                return Err(at(&"give it a name, without control characters"));
            }
            if c.proxies[..i].iter().any(|q| q.name.trim().to_lowercase() == p.name.trim().to_lowercase()) {
                return Err(at(&format_args!("another proxy is called {:?}", p.name.trim())));
            }
            if let Some(why) = p.stray().or_else(|| p.configured().via.problem()) {
                return Err(at(&why));
            }
            if let Some(id) = p.indexers.iter().find(|id| !c.indexers.iter().any(|ix| ix.id == **id)) {
                return Err(at(&format_args!(
                    "names indexer {id}, which the file does not list (a proxy carries the API's indexers by their tags)"
                )));
            }
        }
        if let Some(dir) = path.parent() {
            for d in c.indexers.iter_mut().filter_map(|i| i.definition.as_mut()).chain(c.definitions.iter_mut()) {
                if d.is_relative() {
                    *d = dir.join(&*d);
                }
            }
        }
        Ok(c)
    }

    /// The configuration a start reads: the config file if one is named, with
    /// `launch`'s data directory, API key and settings over the file's.
    pub fn assemble(launch: &Launch) -> Result<ServiceConfig, String> {
        let mut c = match &launch.config {
            Some(path) => ServiceConfig::load(path)?,
            None => serde_json::from_str("{}").expect("every field has a default"),
        };
        if let Some(d) = &launch.data_dir {
            c.data_dir = d.clone();
        }
        if c.data_dir.as_os_str().is_empty() {
            return Err("no data directory: set data_dir in the config file, DREDGR_DATA_DIR or --data-dir".into());
        }
        if let Some(k) = &launch.api_key {
            c.api_key = Some(k.0.clone());
            c.api_key_from_env = true;
        }
        c.given = launch.given.clone();
        Ok(c)
    }

    /// The API key given at start and where (the file or the environment); none: the store's.
    pub fn api_key_given(&self) -> Option<(&str, crate::settings::Source)> {
        let source =
            if self.api_key_from_env { crate::settings::Source::Environment } else { crate::settings::Source::File };
        self.api_key.as_deref().map(|k| (k, source))
    }

    /// The settings given at start, as text for [`crate::settings::Settings::resolve`], which
    /// checks them: the file's, then the environment's and the flags' ([`Launch`]), a later one
    /// winning.
    pub fn settings(&self) -> Vec<(Name, String, crate::settings::Source)> {
        let mut out: Vec<(Name, String)> = Vec::new();
        out.extend(self.deadline_s.map(|s| (Name::DeadlineSeconds, s.to_string())));
        out.extend(self.certificate_validation.map(|v| (Name::CertificateValidation, v.word().to_string())));
        out.extend(self.listen.map(|a| (Name::Listen, a.to_string())));
        out.extend(self.url_base.clone().map(|b| (Name::UrlBase, b)));
        out.extend(self.global_proxy.as_ref().map(|g| (Name::GlobalProxy, g.to_string())));
        out.extend(self.definitions_url.as_ref().map(|u| {
            let text = match u {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Array(a) => a
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                    .collect::<Vec<_>>()
                    .join(" "),
                other => other.to_string(),
            };
            (Name::DefinitionsUrl, text)
        }));
        out.extend(self.history_days.map(|d| (Name::HistoryDays, d.to_string())));
        out.extend(self.log_level.clone().map(|l| (Name::LogLevel, l)));
        out.extend(self.backup_folder.clone().map(|f| (Name::BackupFolder, f)));
        out.extend(self.backup_interval_days.map(|d| (Name::BackupIntervalDays, d.to_string())));
        out.extend(self.backup_retention_days.map(|d| (Name::BackupRetentionDays, d.to_string())));
        out.extend(self.authentication_method.clone().map(|m| (Name::AuthenticationMethod, m)));
        out.extend(self.authentication_required.clone().map(|r| (Name::AuthenticationRequired, r)));
        out.extend(self.allowed_hosts.as_ref().map(|h| (Name::AllowedHosts, h.join(","))));
        out.extend(self.trust_cgnat_ip_addresses.map(|t| (Name::TrustCgnatIpAddresses, t.to_string())));
        out.extend(self.offer_blocklisted_definitions.map(|o| (Name::OfferBlocklistedDefinitions, o.to_string())));
        out.into_iter().map(|(n, t)| (n, t, crate::settings::Source::File)).chain(self.given.iter().cloned()).collect()
    }

    /// The folders of definition files the API offers, in order: the custom folder in the data
    /// directory first, then the downloaded ones of the
    /// sources `sources` lists (`crate::upstream::catalogue_dirs`), then the configured ones.
    pub fn definition_dirs(&self, sources: &str) -> Vec<PathBuf> {
        std::iter::once(custom_dir(&self.data_dir))
            .chain(crate::upstream::catalogue_dirs(&self.data_dir, sources))
            .chain(self.definitions.iter().cloned())
            .collect()
    }
}

/// The folder of the user's own definitions in `data_dir`, offered before every other.
pub fn custom_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("definitions").join("custom")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(indexers: &str) -> Result<ServiceConfig, String> {
        let dir = std::env::temp_dir().join(format!("dredgr-config-{}-{}", std::process::id(), indexers.len()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("dredgr.json");
        std::fs::write(&path, format!("{{\"api_key\": \"k\", \"data_dir\": \"/tmp\", \"indexers\": [{indexers}]}}"))
            .expect("write");
        let c = ServiceConfig::load(&path);
        let _ = std::fs::remove_dir_all(&dir);
        c
    }

    /// The service settings are optional in the file (the store's or the default apply);
    /// those it sets are handed on as written, for `settings` to check.
    #[test]
    fn the_file_lists_only_the_settings_it_sets() {
        use crate::settings::Name;
        let dir = std::env::temp_dir().join(format!("dredgr-config-{}-settings", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("dredgr.json");
        std::fs::write(&path, r#"{"api_key": "k", "data_dir": "/tmp", "url_base": "x/", "certificate_validation": "disabled", "global_proxy": {"kind": "socks5", "host": "p", "port": 1080, "username": "u", "password": "pw"}}"#).expect("write");
        let c = ServiceConfig::load(&path).expect("loads");
        assert!(!format!("{c:?}").contains("pw"), "the global proxy's password in Debug");
        let set = c.settings();
        assert_eq!(
            set.iter().map(|s| s.0).collect::<Vec<_>>(),
            [Name::CertificateValidation, Name::UrlBase, Name::GlobalProxy]
        );
        assert_eq!(
            set[..2],
            [
                (Name::CertificateValidation, "disabled".to_string(), crate::settings::Source::File),
                (Name::UrlBase, "x/".to_string(), crate::settings::Source::File)
            ]
        );
        let s = crate::settings::Settings::resolve(&set, &[]).expect("resolves");
        let g = s.values.global_proxy.as_ref().expect("the file's global proxy");
        assert_eq!((g.proxy.address().as_str(), g.proxy.password.as_str(), g.bypass_local), ("p:1080", "pw", true));
        assert!(!format!("{s:?}").contains("pw"), "the global proxy's password in Debug");
        std::fs::write(&path, r#"{"api_key": "k", "data_dir": "/tmp", "deadline_s": 0, "listen": "[::]:9696"}"#)
            .expect("write");
        let set = ServiceConfig::load(&path).expect("loads").settings();
        assert_eq!(
            set,
            vec![
                (Name::DeadlineSeconds, "0".to_string(), crate::settings::Source::File),
                (Name::Listen, "[::]:9696".to_string(), crate::settings::Source::File)
            ]
        );
        assert!(crate::settings::Settings::resolve(&set, &[]).is_err(), "a deadline of 0 is refused at start");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A native tracker by its id, its settings checked when the file is read: an
    /// unknown tracker, an unknown setting, a missing credential are refused; one kind only.
    /// Every config file the users' guide shows (`docs/user/configuration.md`) loads,
    /// and its settings are taken.
    #[test]
    fn the_guides_config_files_load() {
        let guide = include_str!("../../../docs/user/configuration.md");
        let blocks: Vec<&str> =
            guide.split("```json\n").skip(1).map(|b| b.split("```").next().expect("a block ends")).collect();
        assert!(blocks.len() >= 2, "the guide's examples are gone");
        let dir = std::env::temp_dir().join(format!("dredgr-config-{}-guide", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        for (i, block) in blocks.iter().enumerate() {
            let path = dir.join(format!("{i}.json"));
            std::fs::write(&path, block).expect("write");
            let c = ServiceConfig::load(&path).unwrap_or_else(|e| panic!("the guide's example {i} does not load: {e}"));
            crate::settings::Settings::resolve(&c.settings(), &[])
                .unwrap_or_else(|e| panic!("the guide's example {i}'s settings: {e}"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_native_indexer_is_read_and_checked() {
        let ok = r#"{"id": 1, "name": "a", "base_url": "https://avistaz.to/", "native": "avistaz", "settings": [["username", "u"], ["password", "p"], ["pid", "x"], ["freeleechOnly", "true"]]}"#;
        assert_eq!(load(ok).expect("loads").indexers[0].native.as_deref(), Some("avistaz"));
        for (bad, why) in [
            (ok.replace("\"avistaz\", \"settings", "\"nosuch\", \"settings"), "no native tracker nosuch"),
            (ok.replace("freeleechOnly", "freeleech"), "no setting freeleech"),
            (ok.replace(r#"["pid", "x"], "#, ""), "setting pid is required"),
            (ok.replace(r#""native": "avistaz""#, r#""native": "avistaz", "torznab": {}"#), "exactly one of"),
        ] {
            let e = load(&bad).expect_err(why);
            assert!(e.contains(why), "{e}");
        }
    }

    /// An indexer is a definition, a Torznab site or a Newznab site, exactly one; a Torznab or
    /// Newznab one's API path is `/api` unless given.
    #[test]
    fn an_indexer_is_a_definition_or_a_torznab_or_newznab_site() {
        use dredgr_engine::newznab::Protocol;
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {"api_key": "s"}}, {"id": 2, "name": "b", "base_url": "http://y/", "definition": "b.yml"}, {"id": 3, "name": "c", "base_url": "http://z/", "newznab": {"api_path": "/nz"}}"#).expect("loads");
        let (tz, protocol) = c.indexers[0].generic().expect("torznab");
        assert_eq!((tz.api_path.as_str(), tz.api_key.as_deref(), protocol), ("/api", Some("s"), Protocol::Torrent));
        assert!(c.indexers[1].definition.as_ref().is_some_and(|d| d.is_absolute() && d.ends_with("b.yml")));
        assert!(c.indexers[1].generic().is_none());
        let (nz, protocol) = c.indexers[2].generic().expect("newznab");
        assert_eq!((nz.api_path.as_str(), nz.api_key.as_deref(), protocol), ("/nz", None, Protocol::Usenet));
        assert!(load(r#"{"id": 1, "name": "a", "base_url": "http://x/"}"#).is_err(), "neither");
        assert!(
            load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "definition": "a.yml", "torznab": {}}"#).is_err(),
            "both"
        );
        assert!(
            load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {}, "newznab": {}}"#).is_err(),
            "torznab and newznab"
        );
    }

    /// The file's proxies: each names the file's indexers it carries; ids and names
    /// once; what a proxy's protocol cannot take refuses the file; the password never in `Debug`.
    #[test]
    fn the_files_proxies_name_the_files_indexers() {
        let dir = std::env::temp_dir().join(format!("dredgr-config-{}-proxies", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("dredgr.json");
        let with = |proxies: &str| {
            std::fs::write(&path, format!(r#"{{"api_key": "k", "data_dir": "/tmp", "indexers": [{{"id": 4, "name": "a", "base_url": "http://x/", "torznab": {{}}}}], "proxies": [{proxies}]}}"#)).expect("write");
            ServiceConfig::load(&path)
        };
        let c = with(r#"{"id": 2, "name": "Vpn", "kind": "socks5", "host": "10.0.0.1", "port": 1080, "username": "u", "password": "p-SECRET", "indexers": [4, 4]}, {"id": 1, "name": "web", "kind": "http", "host": "proxy.lan", "port": 3128}"#).expect("loads");
        let p = c.proxies[0].configured();
        assert_eq!(
            (p.id, p.name.as_str(), p.via.proxy().map(|x| x.kind), p.indexers.as_slice(), p.source),
            (2, "Vpn", Some(crate::proxy::Kind::Socks5), &[4][..], Source::File)
        );
        assert_eq!(
            (c.proxies[1].configured().via.proxy().map(|x| x.username.as_str()), c.proxies[1].indexers.len()),
            (Some(""), 0)
        );
        let c = with(r#"{"id": 3, "name": "fs", "kind": "flaresolverr", "url": "http://localhost:8191/", "indexers": [4]}, {"id": 5, "name": "fs5", "kind": "flaresolverr", "url": "https://fs.lan/x", "timeout": 5}"#).expect("solvers load");
        let solver = |i: usize| c.proxies[i].configured().via.solver().cloned().expect("a solver");
        assert_eq!(
            (solver(0).url.as_str(), solver(0).timeout.as_secs(), c.proxies[0].configured().indexers),
            ("http://localhost:8191/", 60, vec![4])
        );
        assert_eq!(solver(1).timeout.as_secs(), 5);
        assert!(!format!("{c:?}").contains("SECRET"), "{c:?}");
        for bad in [
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1, "indexers": [5]}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1}, {"id": 1, "name": "b", "kind": "http", "host": "h", "port": 1}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1}, {"id": 2, "name": "A", "kind": "http", "host": "h", "port": 1}"#,
            r#"{"id": 0, "name": "a", "kind": "http", "host": "h", "port": 1}"#,
            r#"{"id": 1, "name": "", "kind": "http", "host": "h", "port": 1}"#,
            r#"{"id": 1, "name": "a", "kind": "socks4", "host": "h", "port": 1, "password": "p"}"#,
            r#"{"id": 1, "name": "a", "kind": "socks5", "host": "h", "port": 1, "password": "p"}"#,
            r#"{"id": 1, "name": "a", "kind": "https", "host": "h", "port": 1}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h:80", "port": 1}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 0}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1, "tags": [1]}"#,
            r#"{"id": 1, "name": "a", "kind": "flaresolverr"}"#,
            r#"{"id": 1, "name": "a", "kind": "flaresolverr", "url": "localhost:8191"}"#,
            r#"{"id": 1, "name": "a", "kind": "flaresolverr", "url": "http://h/", "timeout": 0}"#,
            r#"{"id": 1, "name": "a", "kind": "flaresolverr", "url": "http://h/", "host": "h", "port": 1}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1, "url": "http://h/"}"#,
            r#"{"id": 1, "name": "a", "kind": "http", "host": "h", "port": 1, "timeout": 60}"#,
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An indexer's options: Prowlarr's defaults when left out; set ones as written;
    /// values the apps or Prowlarr refuse, and torrent options on a Newznab site, refuse the file.
    #[test]
    fn an_indexers_options_are_checked() {
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {}}, {"id": 2, "name": "b", "base_url": "http://y/", "torznab": {}, "options": {"enable": false, "priority": 1, "minimum_seeders": 0, "seed_ratio": 2.5, "seed_time_minutes": 60, "pack_seed_time_minutes": 2147483647, "prefer_magnet_url": true}}, {"id": 3, "name": "c", "base_url": "http://z/", "newznab": {}, "options": {"priority": 50}}"#).expect("loads");
        assert_eq!(c.indexers[0].options, IndexerOptions::default());
        assert_eq!(c.indexers[0].options.priority, 25);
        assert!(c.indexers[0].options.enable);
        assert_eq!(
            c.indexers[1].options,
            IndexerOptions {
                enable: false,
                priority: 1,
                minimum_seeders: Some(0),
                seed_ratio: Some(2.5),
                seed_time_minutes: Some(60),
                pack_seed_time_minutes: Some(2_147_483_647),
                prefer_magnet_url: true,
                ..IndexerOptions::default()
            }
        );
        assert_eq!(c.indexers[2].options.priority, 50);
        assert_eq!(
            (c.indexers[0].options.query_limit, c.indexers[0].options.grab_limit, c.indexers[0].options.limits_unit),
            (None, None, LimitsUnit::Day),
            "no limits, a day"
        );
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "newznab": {}, "options": {"query_limit": 1, "grab_limit": 2147483647, "limits_unit": "hour"}}"#).expect("loads");
        assert_eq!(
            (c.indexers[0].options.query_limit, c.indexers[0].options.grab_limit, c.indexers[0].options.limits_unit),
            (Some(1), Some(2_147_483_647), LimitsUnit::Hour)
        );
        assert_eq!(c.indexers[0].options.redirect, None);
        assert!(c.indexers[0].options.redirect_on(true) && !c.indexers[0].options.redirect_on(false));
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "newznab": {}, "options": {"redirect": true}}, {"id": 2, "name": "b", "base_url": "http://y/", "torznab": {}, "options": {"redirect": true}}, {"id": 3, "name": "c", "base_url": "http://z/", "definition": "c.yml", "options": {"redirect": false}}"#).expect("loads");
        assert_eq!(
            c.indexers.iter().map(|i| i.options.redirect).collect::<Vec<_>>(),
            [Some(true), Some(true), Some(false)]
        );
        assert!(c.indexers[1].options.redirect_on(false) && !c.indexers[2].options.redirect_on(false));
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "definition": "a.yml", "options": {"vip_expiration": "2028-02-29"}}"#).expect("loads");
        assert_eq!(
            (c.indexers[0].options.vip_expiration.as_deref(), vip_day("2028-02-29")),
            (Some("2028-02-29"), Some(dredgr_engine::date::days_from_civil(2028, 2, 29)))
        );
        assert_eq!(vip_day("1970-01-02"), Some(1));
        for not in [
            "2027-02-29",
            "2027-13-01",
            "2027-00-10",
            "2027-01-32",
            "2027-1-05",
            "+027-01-05",
            "0999-01-01",
            " 2027-01-05",
            "2027-01-05T00:00",
            "05.01.2027",
            "",
        ] {
            assert_eq!(vip_day(not), None, "{not}");
        }
        for bad in [
            r#""torznab": {}, "options": {"vip_expiration": "2027-02-29"}"#,
            r#""torznab": {}, "options": {"vip_expiration": ""}"#,
            r#""newznab": {}, "options": {"redirect": false}"#,
            r#""torznab": {}, "options": {"redirect": 1}"#,
            r#""torznab": {}, "options": {"priority": 0}"#,
            r#""torznab": {}, "options": {"priority": 51}"#,
            r#""torznab": {}, "options": {"seed_ratio": 0}"#,
            r#""torznab": {}, "options": {"seed_ratio": -1.5}"#,
            r#""torznab": {}, "options": {"seed_time_minutes": 0}"#,
            r#""torznab": {}, "options": {"pack_seed_time_minutes": 2147483648}"#,
            r#""torznab": {}, "options": {"minimum_seeders": 2147483648}"#,
            r#""torznab": {}, "options": {"seeds": 1}"#,
            r#""newznab": {}, "options": {"seed_ratio": 1}"#,
            r#""newznab": {}, "options": {"prefer_magnet_url": true}"#,
            r#""newznab": {}, "options": {"minimum_seeders": 1}"#,
            r#""torznab": {}, "options": {"query_limit": 0}"#,
            r#""torznab": {}, "options": {"grab_limit": 0}"#,
            r#""torznab": {}, "options": {"grab_limit": -1}"#,
            r#""newznab": {}, "options": {"query_limit": 2147483648}"#,
            r#""torznab": {}, "options": {"limits_unit": "week"}"#,
            r#""torznab": {}, "options": {"limits_unit": "Hour"}"#,
        ] {
            assert!(load(&format!(r#"{{"id": 1, "name": "a", "base_url": "http://x/", {bad}}}"#)).is_err(), "{bad}");
        }
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn env(v: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        v.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
    }

    /// The command line and the environment: the commands, the config file and
    /// data directory from either (a flag over a variable), the settings as given (variables
    /// first, then flags), the API key from the environment only, misspelt variables kept for
    /// the warning and the tools' own left alone.
    #[test]
    fn the_launch_reads_flags_and_variables() {
        use crate::settings::Source::{Environment, Flag};
        let (c, l) = Launch::read(os(&["--config", "a.json"]), env(&[])).expect("reads");
        assert_eq!((c, l), (Command::Serve, Launch { config: Some("a.json".into()), ..Launch::default() }));
        let (c, l) = Launch::read(
            os(&[
                "import",
                "b.zip",
                "--data-dir=/flag",
                "--url-base=",
                "--listen",
                "[::]:9797",
                "--log-level",
                "debug",
            ]),
            env(&[
                ("DREDGR_CONFIG", "/e/c.json"),
                ("DREDGR_DATA_DIR", "/env"),
                ("DREDGR_LOG_LEVEL", "warn"),
                ("DREDGR_DEADLINE_S", "20"),
                ("DREDGR_API_KEY", "envkey"),
                ("DREDGR_LISTN", "x"),
                ("DREDGR_CONTAINED", "1"),
                ("PATH", "/bin"),
            ]),
        )
        .expect("reads");
        assert_eq!(c, Command::Import("b.zip".into()));
        assert_eq!(
            (l.config.as_deref(), l.data_dir.as_deref(), l.api_key.as_ref().map(|k| k.0.as_str())),
            (Some(std::path::Path::new("/e/c.json")), Some(std::path::Path::new("/flag")), Some("envkey"))
        );
        assert_eq!(
            l.given,
            [
                (Name::DeadlineSeconds, "20".into(), Environment),
                (Name::LogLevel, "warn".into(), Environment),
                (Name::UrlBase, String::new(), Flag),
                (Name::Listen, "[::]:9797".into(), Flag),
                (Name::LogLevel, "debug".into(), Flag)
            ]
        );
        assert_eq!(l.ignored, ["DREDGR_LISTN"]);
        assert!(!format!("{l:?}").contains("envkey"), "the key in Debug");
        assert_eq!(
            Launch::read(os(&["restore", "r.zip"]), env(&[])).expect("reads").0,
            Command::Restore("r.zip".into())
        );
        assert_eq!(Launch::read(os(&["--version"]), env(&[])).expect("reads").0, Command::Version);
        #[cfg(windows)]
        assert_eq!(Launch::read(os(&["service", "--data-dir", r"C:\d"]), env(&[])).expect("reads").0, Command::Service);
        #[cfg(not(windows))]
        assert!(Launch::read(os(&["service"]), env(&[])).unwrap_err().contains("\"service\" is not a command"));
        assert_eq!(Launch::read(os(&["--help"]), env(&[])).expect("reads").0, Command::Help);
        assert_eq!(Launch::read(os(&["-h"]), env(&[])).expect("reads").0, Command::Help);
        assert!(Launch::read(os(&["--help=x"]), env(&[])).is_err(), "--help takes no value");
        let proxy = r#"{"kind":"http","host":"p","port":1}"#;
        assert_eq!(
            Launch::read(os(&["--global-proxy", proxy]), env(&[])).expect("no password").1.given,
            [(Name::GlobalProxy, proxy.into(), Flag)]
        );
        for (args, vars, says) in [
            (&["--api-key", "k"][..], &[][..], "DREDGR_API_KEY"),
            (&["--api-key=k"], &[], "DREDGR_API_KEY"),
            (
                &["--global-proxy", r#"{"kind":"http","host":"p","port":1,"username":"u","password":"pw"}"#],
                &[],
                "DREDGR_GLOBAL_PROXY",
            ),
            (&["--listen", "a", "--listen=b"], &[], "--listen is given twice"),
            (&["--config"], &[], "--config needs a value"),
            (&["--data-dir", ""], &[], "--data-dir is empty"),
            (&["--deadline"], &[], "\"--deadline\" is not a command or flag"),
            (&["--version=1"], &[], "is not a command or flag"),
            (&["serve"], &[], "\"serve\" is not a command"),
            (&["import", "a.zip", "restore", "b.zip"], &[], "\"restore\" is not a command"),
            (&[], &[("DREDGR_DATA_DIR", "")], "DREDGR_DATA_DIR is empty"),
        ] {
            let got = Launch::read(os(args), env(vars)).map(|_| ()).unwrap_err();
            assert!(got.contains(says), "{args:?} {vars:?}: {got}");
            assert!(!got.contains("pw"), "{got}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            let bad = OsString::from_vec(vec![0xff]);
            assert!(
                Launch::read(Vec::<OsString>::new(), vec![(OsString::from("DREDGR_LISTEN"), bad.clone())])
                    .unwrap_err()
                    .contains("DREDGR_LISTEN is not UTF-8")
            );
            assert!(
                Launch::read(Vec::<OsString>::new(), vec![(OsString::from("DREDGR_SOMETHING"), bad.clone())]).is_ok(),
                "an unknown one is only warned of"
            );
            assert!(Launch::read(vec![OsString::from("--listen"), bad], Vec::new()).is_err());
        }
    }

    /// The configuration from a launch: no file needed when the data directory is given; the
    /// variables' and flags' data directory, API key and settings over the file's.
    #[test]
    fn the_environment_and_flags_go_over_the_file() {
        use crate::settings::Source::{Environment, File, Flag};
        let launch = |args: &[&str], vars: &[(&str, &str)]| Launch::read(os(args), env(vars)).expect("reads").1;
        let none = ServiceConfig::assemble(&launch(&[], &[])).map(|_| ()).unwrap_err();
        assert_eq!(none, "no data directory: set data_dir in the config file, DREDGR_DATA_DIR or --data-dir");
        let c = ServiceConfig::assemble(&launch(
            &["--data-dir", "/d", "--history-days", "3"],
            &[("DREDGR_API_KEY", "envkey")],
        ))
        .expect("no file needed");
        assert_eq!(
            (c.data_dir.as_path(), c.api_key_given(), c.indexers.len()),
            (std::path::Path::new("/d"), Some(("envkey", Environment)), 0)
        );
        assert_eq!(c.settings(), [(Name::HistoryDays, "3".into(), Flag)]);
        assert!(
            ServiceConfig::assemble(&launch(&["--data-dir", "/d"], &[]))
                .expect("no key: the store's")
                .api_key_given()
                .is_none()
        );
        for blank in ["", " "] {
            assert!(
                ServiceConfig::assemble(&launch(&["--data-dir", "/d"], &[("DREDGR_API_KEY", blank)]))
                    .expect("blank: the store's")
                    .api_key_given()
                    .is_none(),
                "a blank variable is not given"
            );
        }

        let dir = std::env::temp_dir().join(format!("dredgr-config-{}-launch", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("dredgr.json");
        std::fs::write(&path, r#"{"api_key": "filekey", "data_dir": "/file", "deadline_s": 30, "log_level": "info"}"#)
            .expect("write");
        let file = path.to_str().expect("utf-8");
        let c = ServiceConfig::assemble(&launch(&["--config", file], &[])).expect("the file alone");
        assert_eq!((c.data_dir.as_path(), c.api_key_given()), (std::path::Path::new("/file"), Some(("filekey", File))));
        let c = ServiceConfig::assemble(&launch(
            &["--deadline-s", "10"],
            &[
                ("DREDGR_CONFIG", file),
                ("DREDGR_DATA_DIR", "/env"),
                ("DREDGR_API_KEY", "envkey"),
                ("DREDGR_DEADLINE_S", "20"),
            ],
        ))
        .expect("over the file");
        assert_eq!(
            (c.data_dir.as_path(), c.api_key_given()),
            (std::path::Path::new("/env"), Some(("envkey", Environment)))
        );
        let s = crate::settings::Settings::resolve(&c.settings(), &[]).expect("resolves");
        assert_eq!((s.values.deadline_s, s.source(Name::DeadlineSeconds), s.source(Name::LogLevel)), (10, Flag, File));
        let c =
            ServiceConfig::assemble(&launch(&["--config", file], &[("DREDGR_API_KEY", "")])).expect("a blank variable");
        assert_eq!(c.api_key_given(), Some(("filekey", File)), "a blank variable leaves the file's key");
        let c = ServiceConfig::assemble(&launch(
            &["--config", file, "--data-dir", "/flag"],
            &[("DREDGR_DATA_DIR", "/env")],
        ))
        .expect("a flag over a variable");
        assert_eq!(c.data_dir, std::path::Path::new("/flag"));
        std::fs::write(&path, r#"{"api_key": "filekey"}"#).expect("write");
        assert!(
            ServiceConfig::assemble(&launch(&["--config", file], &[])).is_err(),
            "a file without data_dir needs it given"
        );
        assert!(ServiceConfig::assemble(&launch(&["--config", file], &[("DREDGR_DATA_DIR", "/env")])).is_ok());
        let missing =
            ServiceConfig::assemble(&launch(&["--config", "/nonexistent/dredgr.json", "--data-dir", "/d"], &[]))
                .map(|_| ())
                .unwrap_err();
        assert!(missing.starts_with("/nonexistent/dredgr.json: "), "a named file must be there: {missing}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
