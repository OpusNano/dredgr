//! Service configuration, read once at start.
//!
//! One JSON file holds the service settings and, optionally, indexers. A setting the file leaves
//! out may be set through the API (kept in the store); one the file sets is the file's
//! (`crate::settings`, D-173). The indexers live in the
//! store (`docs/DESIGN.md` 3.6): those the file lists are written to it at each start and the
//! file stays their authority (`store::indexers`, D-160); the bench, the comparison harness and
//! the tests configure dredgr this way.

use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// Address and port to listen on; Prowlarr's port by default, so apps need no change.
    #[serde(default)]
    pub listen: Option<SocketAddr>,
    /// The API key the apps send (`apikey=` or `X-Api-Key`). Left out: the one an import of a
    /// Prowlarr backup stored (D-192); one of the two is needed.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Where dredgr keeps its state: the store, the download-link key.
    pub data_dir: PathBuf,
    /// A path prefix when dredgr sits behind a reverse proxy under a sub-path (`/dredgr`).
    #[serde(default)]
    pub url_base: Option<String>,
    /// How long a feed request may take before dredgr answers with a failure (D-024).
    #[serde(default)]
    pub deadline_s: Option<u64>,
    /// Which sites' certificates are checked (Prowlarr's setting and values: `enabled`, the
    /// default; `disabledForLocalAddresses`; `disabled`; D-152). Sites addressed as this machine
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
    /// Proxies to reach sites through (PX-a2b, D-209), each naming the file's indexers it
    /// carries; written to the store at each start like the indexers, and changed only here.
    #[serde(default)]
    pub proxies: Vec<ProxyConfig>,
    /// The global proxy (PX-a3a, D-218), carrying the requests of indexers without a proxy of
    /// their own: `{"kind": "http", "host": "proxy.lan", "port": 3128, "username": "",
    /// "password": "", "bypass": ["*.example.org"], "bypass_local": true}` (`crate::proxy::Global`;
    /// checked by `crate::settings`). Left out: none, or the one set through the API.
    #[serde(default)]
    pub global_proxy: Option<serde_json::Value>,
    /// Where the upstream definitions are downloaded from (DF-a1, D-229): a zip archive of
    /// `<id>.yml` files, Prowlarr's `package.zip` by default; `""`: none downloaded. Left out:
    /// the default, or the one set through the API.
    #[serde(default)]
    pub definitions_url: Option<String>,
    /// How many days of history are kept (D-257): 30 by default, 0 keeps everything. Left
    /// out: the default, or the one set through the API.
    #[serde(default)]
    pub history_days: Option<u32>,
    /// How much is logged (OP-a2, D-260): `error`, `warn`, `info` (the default) or `debug`.
    /// Left out: the default, or the one set through the API.
    #[serde(default)]
    pub log_level: Option<String>,
}

/// A proxy the config file lists. The API's proxies are bound by tags; the file's indexers
/// hold none (D-172), so a file's proxy names the indexers it carries. A FlareSolverr is one
/// (D-222): `{"id": 1, "name": "fs", "kind": "flaresolverr", "url": "http://localhost:8191/",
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
        let proxy = |kind| crate::proxy::Via::Proxy(crate::proxy::Proxy { kind, host: self.host.clone(), port: self.port, username: self.username.clone(), password: self.password.clone() });
        let via = match self.kind {
            ProxyKind::Http => proxy(crate::proxy::Kind::Http),
            ProxyKind::Socks4 => proxy(crate::proxy::Kind::Socks4),
            ProxyKind::Socks5 => proxy(crate::proxy::Kind::Socks5),
            ProxyKind::Flaresolverr => crate::proxy::Via::Solver(crate::solver::Solver { url: self.url.clone(), timeout: self.timeout.map_or(crate::solver::DEFAULT_TIMEOUT, std::time::Duration::from_secs) }),
        };
        crate::proxy::Configured { id: self.id, name: self.name.trim().to_string(), via, tags: Vec::new(), indexers, source: Source::File }
    }

    /// What its kind cannot take: a FlareSolverr has no host, port or credentials; a proxy no
    /// URL or timeout.
    fn stray(&self) -> Option<&'static str> {
        let solver = self.kind == ProxyKind::Flaresolverr;
        if solver && (!self.host.is_empty() || self.port != 0 || !self.username.is_empty() || !self.password.is_empty()) {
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
    /// through instead of run by a definition (D-138, D-139).
    #[serde(default)]
    pub torznab: Option<TorznabConfig>,
    /// A Generic Newznab indexer: the same for a Usenet site and its nzb files (D-140).
    #[serde(default)]
    pub newznab: Option<TorznabConfig>,
    /// A native tracker (`dredgr-native`, NT-a2): its id (`avistaz`), its settings in `settings`.
    #[serde(default)]
    pub native: Option<String>,
    /// The site address to use (one of the definition's `links`, or another mirror; for
    /// Torznab, the address the API path follows).
    pub base_url: String,
    /// Settings by name, as text (`true`/`false` for checkboxes, commas for multi-selects).
    #[serde(default)]
    pub settings: Vec<(String, String)>,
    /// A fixed limit in seconds on each request to the site, instead of the one learned from
    /// its answers (P16); the service deadline still applies.
    #[serde(default)]
    pub request_timeout_s: Option<u64>,
    /// The tags the indexer holds (`store::tags`), by id, ascending, each once. Set through the
    /// API only: the config file's indexers hold none (D-172).
    #[serde(skip)]
    pub tags: Vec<u32>,
    /// The sync profile (`store::apps`) that says which of the apps' searches it serves. Set
    /// through the API only: the config file's indexers have the default (D-176).
    #[serde(skip, default = "default_sync_profile")]
    pub sync_profile: u32,
    /// The enable switch, the priority and the torrent options the apps are given (SY-d1).
    #[serde(default)]
    pub options: IndexerOptions,
    /// Where the indexer was made: the config file (its authority, D-160) or the API. Not read
    /// from the file: everything the file lists is the file's.
    #[serde(skip)]
    pub source: Source,
}

fn default_sync_profile() -> u32 {
    crate::store::apps::DEFAULT_PROFILE
}

/// An indexer's options besides the site's own (Prowlarr's `enable`, `priority` and torrent
/// settings, SY-d1, D-183): whether it is used, and what the apps are told about it when it is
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
    /// file's download link (applied to the feed by SY-d2).
    #[serde(default)]
    pub prefer_magnet_url: bool,
    /// At most this many queries (searches of any kind, RSS and paging, failed ones too; not
    /// caps) in the last `limits_unit`; unset: no limit. Past it every feed request is answered
    /// 429 without asking the site (Prowlarr's, D-185).
    #[serde(default)]
    pub query_limit: Option<u32>,
    /// At most this many grabs (files and magnets) in the last `limits_unit`; unset: no limit.
    #[serde(default)]
    pub grab_limit: Option<u32>,
    /// The window both limits count back over from now: an hour or a day (Prowlarr's default).
    #[serde(default)]
    pub limits_unit: LimitsUnit,
    /// Whether a grab answers the app with a redirect to the site's own link instead of
    /// fetching the file through dredgr (Prowlarr's `redirect`, RD-a2, D-190). Unset: the kind's
    /// default, on for Newznab (and it cannot be off there: Prowlarr refuses it), off for the
    /// rest. Honoured where Prowlarr honours it (Generic Torznab and Newznab); a definition keeps
    /// it without effect, as Prowlarr's do (D-189).
    #[serde(default)]
    pub redirect: Option<bool>,
}

/// The window an indexer's query and grab limits count back over from now (rolling, not the
/// calendar hour or day; observed, D-185).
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
        IndexerOptions { enable: true, priority: DEFAULT_PRIORITY, minimum_seeders: None, seed_ratio: None, seed_time_minutes: None, pack_seed_time_minutes: None, prefer_magnet_url: false, query_limit: None, grab_limit: None, limits_unit: LimitsUnit::Day, redirect: None }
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
        self.minimum_seeders.is_some() || self.seed_ratio.is_some() || self.seed_time_minutes.is_some() || self.pack_seed_time_minutes.is_some() || self.prefer_magnet_url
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
            return p("minimum_seeders, seed_ratio, seed_time_minutes, pack_seed_time_minutes, prefer_magnet_url", "torrent", "a Newznab indexer's releases are nzb files: these are for torrent indexers only; leave them out");
        }
        if self.minimum_seeders.is_some_and(|n| n > APP_INT_MAX) {
            return p("minimum_seeders", "torrent.minimumSeeders", "give 0 to 2147483647, or leave it out for the sync profile's");
        }
        if self.seed_ratio.is_some_and(|r| !(r.is_finite() && r > 0.0 && r <= 1e9)) {
            return p("seed_ratio", "torrent.seedRatio", "give a number above 0, or leave it out for the download client's default");
        }
        if self.seed_time_minutes.is_some_and(|m| m == 0 || m > APP_INT_MAX) {
            return p("seed_time_minutes", "torrent.seedTimeMinutes", "give 1 to 2147483647 minutes, or leave it out for the download client's default");
        }
        if self.pack_seed_time_minutes.is_some_and(|m| m == 0 || m > APP_INT_MAX) {
            return p("pack_seed_time_minutes", "torrent.packSeedTimeMinutes", "give 1 to 2147483647 minutes, or leave it out for the download client's default");
        }
        // Prowlarr refuses 0 and below ("Should be greater than zero", D-185); its field is an
        // `int`.
        if self.query_limit.is_some_and(|n| n == 0 || n > APP_INT_MAX) {
            return p("query_limit", "queryLimit", "should be greater than zero (at most 2147483647); leave it out for no limit");
        }
        if self.grab_limit.is_some_and(|n| n == 0 || n > APP_INT_MAX) {
            return p("grab_limit", "grabLimit", "should be greater than zero (at most 2147483647); leave it out for no limit");
        }
        // Prowlarr's rule and text (D-189): "Redirect must be enabled for Usenet indexers".
        if usenet && self.redirect == Some(false) {
            return p("redirect", "redirect", "redirect must be enabled for Usenet indexers (a Newznab grab goes to the site's own link); give true or leave it out");
        }
        None
    }
}

/// A value [`IndexerOptions`] cannot hold: its name in the config file and in the API, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionProblem {
    pub file: &'static str,
    pub api: &'static str,
    pub why: &'static str,
}

/// Where an indexer was made, which decides who may change it (D-160 (2)).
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

// Debug output never shows a secret (DESIGN 3.6): API keys and setting values are written as
// set or unset; setting names are kept.
const SET: &str = "<set>";

fn secret(v: &Option<String>) -> Option<&'static str> {
    v.as_ref().map(|_| SET)
}

impl std::fmt::Debug for ServiceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceConfig")
            .field("listen", &self.listen)
            .field("api_key", &SET)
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
        f.debug_struct("TorznabConfig").field("api_path", &self.api_path).field("api_key", &secret(&self.api_key)).field("additional_parameters", &self.additional_parameters).finish()
    }
}

fn default_api_path() -> String {
    "/api".to_string()
}

impl IndexerConfig {
    /// A Generic Torznab or Newznab indexer's settings and which of the two it is.
    pub fn generic(&self) -> Option<(&TorznabConfig, dredgr_engine::newznab::Protocol)> {
        use dredgr_engine::newznab::Protocol;
        self.torznab.as_ref().map(|t| (t, Protocol::Torrent)).or_else(|| self.newznab.as_ref().map(|n| (n, Protocol::Usenet)))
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
            if [i.definition.is_some(), i.torznab.is_some(), i.newznab.is_some(), i.native.is_some()].iter().filter(|&&k| k).count() != 1 {
                return Err(format!("{}: indexer {} needs exactly one of a definition, torznab, newznab or native settings", path.display(), i.id));
            }
            if let Some(n) = &i.native
                && let Err(e) = dredgr_native::Native::new(n, &i.base_url, &i.settings)
            {
                return Err(format!("{}: indexer {}: {e}", path.display(), i.id));
            }
            if let Some(p) = i.options.problem(i.newznab.is_some()) {
                return Err(format!("{}: indexer {} options ({}): {}", path.display(), i.id, p.file, p.why));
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
                return Err(at(&format_args!("names indexer {id}, which the file does not list (a proxy carries the API's indexers by their tags)")));
            }
        }
        // Relative definition paths are relative to the configuration file.
        if let Some(dir) = path.parent() {
            for d in c.indexers.iter_mut().filter_map(|i| i.definition.as_mut()).chain(c.definitions.iter_mut()) {
                if d.is_relative() {
                    *d = dir.join(&*d);
                }
            }
        }
        Ok(c)
    }

    /// The settings the file sets, as text for [`crate::settings::Settings::resolve`], which
    /// checks them.
    pub fn settings(&self) -> Vec<(crate::settings::Name, String)> {
        use crate::settings::Name;
        let mut out = Vec::new();
        out.extend(self.deadline_s.map(|s| (Name::DeadlineSeconds, s.to_string())));
        out.extend(self.certificate_validation.map(|v| (Name::CertificateValidation, v.word().to_string())));
        out.extend(self.listen.map(|a| (Name::Listen, a.to_string())));
        out.extend(self.url_base.clone().map(|b| (Name::UrlBase, b)));
        out.extend(self.global_proxy.as_ref().map(|g| (Name::GlobalProxy, g.to_string())));
        out.extend(self.definitions_url.clone().map(|u| (Name::DefinitionsUrl, u)));
        out.extend(self.history_days.map(|d| (Name::HistoryDays, d.to_string())));
        out.extend(self.log_level.clone().map(|l| (Name::LogLevel, l)));
        out
    }

    /// The folders of definition files the API offers, in order: the custom folder in the data
    /// directory first (FEATURES: "Custom definitions folder"), then the downloaded ones
    /// (`crate::upstream`, D-229), then the configured ones.
    pub fn definition_dirs(&self) -> Vec<PathBuf> {
        [custom_dir(&self.data_dir), crate::upstream::dir(&self.data_dir)].into_iter().chain(self.definitions.iter().cloned()).collect()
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
        std::fs::write(&path, format!("{{\"api_key\": \"k\", \"data_dir\": \"/tmp\", \"indexers\": [{indexers}]}}")).expect("write");
        let c = ServiceConfig::load(&path);
        let _ = std::fs::remove_dir_all(&dir);
        c
    }

    /// The service settings are optional in the file (the store's or the default apply, D-173);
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
        assert_eq!(set.iter().map(|s| s.0).collect::<Vec<_>>(), [Name::CertificateValidation, Name::UrlBase, Name::GlobalProxy]);
        assert_eq!(set[..2], [(Name::CertificateValidation, "disabled".to_string()), (Name::UrlBase, "x/".to_string())]);
        let s = crate::settings::Settings::resolve(&set, &[]).expect("resolves");
        let g = s.values.global_proxy.as_ref().expect("the file's global proxy");
        assert_eq!((g.proxy.address().as_str(), g.proxy.password.as_str(), g.bypass_local), ("p:1080", "pw", true));
        assert!(!format!("{s:?}").contains("pw"), "the global proxy's password in Debug");
        std::fs::write(&path, r#"{"api_key": "k", "data_dir": "/tmp", "deadline_s": 0, "listen": "[::]:9696"}"#).expect("write");
        let set = ServiceConfig::load(&path).expect("loads").settings();
        assert_eq!(set, vec![(Name::DeadlineSeconds, "0".to_string()), (Name::Listen, "[::]:9696".to_string())]);
        assert!(crate::settings::Settings::resolve(&set, &[]).is_err(), "a deadline of 0 is refused at start");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A native tracker by its id, its settings checked when the file is read (NT-a2): an
    /// unknown tracker, an unknown setting, a missing credential are refused; one kind only.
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
        assert!(load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "definition": "a.yml", "torznab": {}}"#).is_err(), "both");
        assert!(load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {}, "newznab": {}}"#).is_err(), "torznab and newznab");
    }

    /// The file's proxies (D-209): each names the file's indexers it carries; ids and names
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
        assert_eq!((p.id, p.name.as_str(), p.via.proxy().map(|x| x.kind), p.indexers.as_slice(), p.source), (2, "Vpn", Some(crate::proxy::Kind::Socks5), &[4][..], Source::File));
        assert_eq!((c.proxies[1].configured().via.proxy().map(|x| x.username.as_str()), c.proxies[1].indexers.len()), (Some(""), 0));
        let c = with(r#"{"id": 3, "name": "fs", "kind": "flaresolverr", "url": "http://localhost:8191/", "indexers": [4]}, {"id": 5, "name": "fs5", "kind": "flaresolverr", "url": "https://fs.lan/x", "timeout": 5}"#).expect("solvers load");
        let solver = |i: usize| c.proxies[i].configured().via.solver().cloned().expect("a solver");
        assert_eq!((solver(0).url.as_str(), solver(0).timeout.as_secs(), c.proxies[0].configured().indexers), ("http://localhost:8191/", 60, vec![4]));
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

    /// An indexer's options (D-183): Prowlarr's defaults when left out; set ones as written;
    /// values the apps or Prowlarr refuse, and torrent options on a Newznab site, refuse the file.
    #[test]
    fn an_indexers_options_are_checked() {
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {}}, {"id": 2, "name": "b", "base_url": "http://y/", "torznab": {}, "options": {"enable": false, "priority": 1, "minimum_seeders": 0, "seed_ratio": 2.5, "seed_time_minutes": 60, "pack_seed_time_minutes": 2147483647, "prefer_magnet_url": true}}, {"id": 3, "name": "c", "base_url": "http://z/", "newznab": {}, "options": {"priority": 50}}"#).expect("loads");
        assert_eq!(c.indexers[0].options, IndexerOptions::default());
        assert_eq!(c.indexers[0].options.priority, 25);
        assert!(c.indexers[0].options.enable);
        assert_eq!(c.indexers[1].options, IndexerOptions { enable: false, priority: 1, minimum_seeders: Some(0), seed_ratio: Some(2.5), seed_time_minutes: Some(60), pack_seed_time_minutes: Some(2_147_483_647), prefer_magnet_url: true, ..IndexerOptions::default() });
        assert_eq!(c.indexers[2].options.priority, 50);
        assert_eq!((c.indexers[0].options.query_limit, c.indexers[0].options.grab_limit, c.indexers[0].options.limits_unit), (None, None, LimitsUnit::Day), "no limits, a day");
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "newznab": {}, "options": {"query_limit": 1, "grab_limit": 2147483647, "limits_unit": "hour"}}"#).expect("loads");
        assert_eq!((c.indexers[0].options.query_limit, c.indexers[0].options.grab_limit, c.indexers[0].options.limits_unit), (Some(1), Some(2_147_483_647), LimitsUnit::Hour));
        // Redirect (D-190): unset is the kind's default (on for Usenet only); set as written, but
        // a Newznab indexer cannot have it off.
        assert_eq!(c.indexers[0].options.redirect, None);
        assert!(c.indexers[0].options.redirect_on(true) && !c.indexers[0].options.redirect_on(false));
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "newznab": {}, "options": {"redirect": true}}, {"id": 2, "name": "b", "base_url": "http://y/", "torznab": {}, "options": {"redirect": true}}, {"id": 3, "name": "c", "base_url": "http://z/", "definition": "c.yml", "options": {"redirect": false}}"#).expect("loads");
        assert_eq!(c.indexers.iter().map(|i| i.options.redirect).collect::<Vec<_>>(), [Some(true), Some(true), Some(false)]);
        assert!(c.indexers[1].options.redirect_on(false) && !c.indexers[2].options.redirect_on(false));
        for bad in [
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
}
