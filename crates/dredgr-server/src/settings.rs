//! The service settings: what the config file, the store and the defaults say,
//! and which of them wins.
//!
//! A setting given at start is fixed: the config file's, over it a `DREDGR_*` environment
//! variable's, over both a command-line flag's; the API cannot change it (409), as
//! for the file's indexers. Otherwise the store's value (set through the API)
//! applies, else the default. The deadline and the certificate validation take effect at once (the request
//! path reads them through atomics, `api::Deadline` and `tls::Shared`); the address dredgr
//! listens on and its URL base at the next start. The data directory is given at start only (the
//! store is in it, `crate::config::Launch`); the API key is the one given at start (the file or
//! `DREDGR_API_KEY`), else the one an import stored ([`api_key`]), and never shown.
//!
//! Every value, those given at start included, goes through [`Values::set`]: one place checks
//! them.

use std::net::SocketAddr;

use crate::tls::Validation;

/// A setting, by its name in the API and the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    DeadlineSeconds,
    CertificateValidation,
    Listen,
    UrlBase,
    GlobalProxy,
    DefinitionsUrl,
    HistoryDays,
    LogLevel,
    BackupFolder,
    BackupIntervalDays,
    BackupRetentionDays,
    AuthenticationMethod,
    AuthenticationRequired,
    AllowedHosts,
    TrustCgnatIpAddresses,
    OfferBlocklistedDefinitions,
}

impl Name {
    pub const ALL: [Name; 16] = [
        Name::DeadlineSeconds,
        Name::CertificateValidation,
        Name::Listen,
        Name::UrlBase,
        Name::GlobalProxy,
        Name::DefinitionsUrl,
        Name::HistoryDays,
        Name::LogLevel,
        Name::BackupFolder,
        Name::BackupIntervalDays,
        Name::BackupRetentionDays,
        Name::AuthenticationMethod,
        Name::AuthenticationRequired,
        Name::AllowedHosts,
        Name::TrustCgnatIpAddresses,
        Name::OfferBlocklistedDefinitions,
    ];

    /// The name in the API and the store.
    pub fn key(self) -> &'static str {
        match self {
            Name::DeadlineSeconds => "deadlineSeconds",
            Name::CertificateValidation => "certificateValidation",
            Name::Listen => "listen",
            Name::UrlBase => "urlBase",
            Name::GlobalProxy => "globalProxy",
            Name::DefinitionsUrl => "definitionsUrl",
            Name::HistoryDays => "historyDays",
            Name::LogLevel => "logLevel",
            Name::BackupFolder => "backupFolder",
            Name::BackupIntervalDays => "backupIntervalDays",
            Name::BackupRetentionDays => "backupRetentionDays",
            Name::AuthenticationMethod => "authenticationMethod",
            Name::AuthenticationRequired => "authenticationRequired",
            Name::AllowedHosts => "allowedHosts",
            Name::TrustCgnatIpAddresses => "trustCgnatIpAddresses",
            Name::OfferBlocklistedDefinitions => "offerBlocklistedDefinitions",
        }
    }

    /// The name in the config file.
    pub fn file_key(self) -> &'static str {
        match self {
            Name::DeadlineSeconds => "deadline_s",
            Name::CertificateValidation => "certificate_validation",
            Name::Listen => "listen",
            Name::UrlBase => "url_base",
            Name::GlobalProxy => "global_proxy",
            Name::DefinitionsUrl => "definitions_url",
            Name::HistoryDays => "history_days",
            Name::LogLevel => "log_level",
            Name::BackupFolder => "backup_folder",
            Name::BackupIntervalDays => "backup_interval_days",
            Name::BackupRetentionDays => "backup_retention_days",
            Name::AuthenticationMethod => "authentication_method",
            Name::AuthenticationRequired => "authentication_required",
            Name::AllowedHosts => "allowed_hosts",
            Name::TrustCgnatIpAddresses => "trust_cgnat_ip_addresses",
            Name::OfferBlocklistedDefinitions => "offer_blocklisted_definitions",
        }
    }

    /// The environment variable that sets it: `DREDGR_` and the file's name in capitals.
    pub fn env_key(self) -> String {
        format!("DREDGR_{}", self.file_key().to_ascii_uppercase())
    }

    /// The command-line flag that sets it: `--` and the file's name with `-` for `_`.
    pub fn flag(self) -> String {
        format!("--{}", self.file_key().replace('_', "-"))
    }

    /// How the user named it where `source` gave it, for messages: `the config file's
    /// deadline_s`, `DREDGR_DEADLINE_S`, `--deadline-s`.
    pub fn given_as(self, source: Source) -> String {
        match source {
            Source::File => format!("the config file's {}", self.file_key()),
            Source::Environment => self.env_key(),
            Source::Flag => self.flag(),
            Source::Api => format!("{} set through the API", self.key()),
            Source::Default => format!("{}'s default", self.key()),
        }
    }

    pub fn from_key(key: &str) -> Option<Name> {
        Name::ALL.into_iter().find(|n| n.key() == key)
    }

    /// Whether a change takes effect at once; otherwise at the next start.
    pub fn live(self) -> bool {
        !matches!(self, Name::Listen | Name::UrlBase)
    }

    /// `value` (this setting's text) as a report may show it: the global proxy's password
    /// replaced by `********` (an import's report is printed and answered).
    pub fn shown(self, value: &str) -> String {
        match self {
            Name::GlobalProxy if !value.is_empty() => match crate::proxy::Global::from_text(value) {
                Ok(mut g) => {
                    if !g.proxy.password.is_empty() {
                        std::sync::Arc::make_mut(&mut g.proxy).password = "********".into();
                    }
                    g.text()
                }
                Err(_) => "(not shown: it is not a proxy dredgr reads)".into(),
            },
            _ => value.to_string(),
        }
    }
}

crate::openapi::api_enum! {
    /// Where a setting's value comes from.
    pub enum Source {
        /// Nothing sets it: dredgr's default.
        Default = "default",
        /// The config file; changed there only, then dredgr restarted.
        File = "file",
        /// A `DREDGR_*` environment variable, over the config file; changed there only, then
        /// dredgr restarted.
        Environment = "environment",
        /// A command-line flag, over the config file and the environment; changed there only,
        /// then dredgr restarted.
        Flag = "flag",
        /// Set through this API, kept in dredgr's store.
        Api = "api",
    }
}

impl Source {
    /// Given at start (the config file, the environment, a flag): the API cannot change it, and
    /// neither can an import.
    pub fn fixed(self) -> bool {
        matches!(self, Source::File | Source::Environment | Source::Flag)
    }
}

/// The deadlines taken, in seconds. The apps stop waiting after 100 s, so a deadline
/// above that makes them time out instead of hearing of the failure; up to 600 s is taken (a
/// grab of a large file), more is a mistake, and 0 would fail every request unsent.
pub const DEADLINE_S: std::ops::RangeInclusive<u64> = 1..=600;

/// The days of history taken: 0 keeps everything (Prowlarr's "0 disables"); a hundred years is
/// past any use.
pub const HISTORY_DAYS: std::ops::RangeInclusive<u32> = 0..=36_500;

/// The days between scheduled backups taken: 0 makes none; a year at most (Prowlarr's
/// own form takes 1 to 7).
pub const BACKUP_INTERVAL_DAYS: std::ops::RangeInclusive<u32> = 0..=365;

/// The days a scheduled backup is kept: at least one (the newest is kept anyway); ten
/// years at most (Prowlarr's own form takes 1 to 90).
pub const BACKUP_RETENTION_DAYS: std::ops::RangeInclusive<u32> = 1..=3650;

/// The most hosts `allowedHosts` takes.
pub const ALLOWED_HOSTS_MAX: usize = 100;

/// The settings' values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    /// How long a feed request may take before dredgr answers with a failure.
    pub deadline_s: u64,
    /// Which sites' certificates are checked.
    pub certificate_validation: Validation,
    /// Address and port to listen on; Prowlarr's port by default, so apps need no change.
    pub listen: SocketAddr,
    /// A path prefix when dredgr sits behind a reverse proxy under a sub-path (`/dredgr`):
    /// empty, or `/` and path segments, no `/` at the end.
    pub url_base: String,
    /// The proxy carrying the requests of indexers without a proxy of their own; none by
    /// default. Its text is `crate::proxy::Global`'s, empty for none.
    pub global_proxy: Option<crate::proxy::Global>,
    /// Where definitions are downloaded from: the sources in order, apart by one space
    /// (`crate::upstream::sources`); empty: none are downloaded. Prowlarr/Indexers', then
    /// Jackett's on GitHub by default.
    pub definitions_url: String,
    /// How many days of history are kept: Prowlarr's 30 by default (observed,
    /// its `historyCleanupDays`); 0 keeps everything.
    pub history_days: u32,
    /// How much is logged: `info` by default.
    pub log_level: crate::log::Level,
    /// Where scheduled backups are written: empty is `backups` in the data directory; a
    /// relative path is relative to the data directory.
    pub backup_folder: String,
    /// Days between scheduled backups, Prowlarr's 7 by default; 0 makes none.
    pub backup_interval_days: u32,
    /// Days a scheduled backup is kept, Prowlarr's 28 by default.
    pub backup_retention_days: u32,
    /// How the GUI signs in: no login (the key gate) by default.
    pub authentication_method: crate::auth::Method,
    /// When the login is asked for: always by default.
    pub authentication_required: crate::auth::Required,
    /// The host names (lower case) a local request may name in `Host` and skip the login
    /// (with `disabledForLocalAddresses`), besides IP addresses and `localhost`; none by
    /// default. Their text is the names joined by `,`.
    pub allowed_hosts: Vec<String>,
    /// Whether 100.64.0.0/10 (carrier-grade NAT, Tailscale) counts as local; false by default.
    pub trust_cgnat_ip_addresses: bool,
    /// Whether Jackett's definitions that Prowlarr/Indexers' blocklist names are offered
    /// (`crate::upstream`); false by default, as Prowlarr/Indexers copies none of them (but for
    /// the few `upstream::TAKEN_DESPITE_BLOCKLIST` names, offered either way).
    pub offer_blocklisted_definitions: bool,
}

impl Default for Values {
    fn default() -> Values {
        Values {
            deadline_s: 95,
            certificate_validation: Validation::Enabled,
            listen: SocketAddr::from(([127, 0, 0, 1], 9696)),
            url_base: String::new(),
            global_proxy: None,
            definitions_url: crate::upstream::DEFAULT_URL.to_string(),
            history_days: 30,
            log_level: crate::log::Level::Info,
            backup_folder: String::new(),
            backup_interval_days: 7,
            backup_retention_days: 28,
            authentication_method: crate::auth::Method::None,
            authentication_required: crate::auth::Required::Enabled,
            allowed_hosts: Vec::new(),
            trust_cgnat_ip_addresses: false,
            offer_blocklisted_definitions: false,
        }
    }
}

impl Values {
    /// Set `name` from its text (as the store keeps it, or as the file or the API gives it), or
    /// say why the text is not a value it takes; then nothing changes.
    pub fn set(&mut self, name: Name, text: &str) -> Result<(), String> {
        match name {
            Name::DeadlineSeconds => {
                let s: u64 = text.parse().map_err(|_| format!("{text:?} is not a whole number of seconds"))?;
                if !DEADLINE_S.contains(&s) {
                    return Err(format!("{s} s is not between {} and {} s", DEADLINE_S.start(), DEADLINE_S.end()));
                }
                self.deadline_s = s;
            }
            Name::CertificateValidation => {
                self.certificate_validation = serde_json::from_value(serde_json::Value::String(text.to_string()))
                    .map_err(|_| format!("{text:?} is not enabled, disabledForLocalAddresses or disabled"))?;
            }
            Name::Listen => {
                let a: SocketAddr = text
                    .parse()
                    .map_err(|_| format!("{text:?} is not an address and port (127.0.0.1:9696, [::]:9696)"))?;
                if a.port() == 0 {
                    return Err("port 0 would be a different port at every start, unknown to the apps".into());
                }
                self.listen = a;
            }
            Name::UrlBase => self.url_base = url_base(text)?,
            Name::GlobalProxy => {
                self.global_proxy = if text.is_empty() { None } else { Some(crate::proxy::Global::from_text(text)?) }
            }
            Name::DefinitionsUrl => self.definitions_url = definitions_url(text)?,
            Name::HistoryDays => {
                let d: u32 = text.parse().map_err(|_| format!("{text:?} is not a whole number of days"))?;
                if !HISTORY_DAYS.contains(&d) {
                    return Err(format!("{d} days is not between {} and {}", HISTORY_DAYS.start(), HISTORY_DAYS.end()));
                }
                self.history_days = d;
            }
            Name::LogLevel => {
                self.log_level = crate::log::Level::from_word(text)
                    .ok_or_else(|| format!("{text:?} is not error, warn, info or debug"))?
            }
            Name::BackupFolder => {
                if text.chars().any(char::is_control) {
                    return Err(format!("{text:?} holds a control character"));
                }
                self.backup_folder = text.to_string();
            }
            Name::BackupIntervalDays => self.backup_interval_days = days_in(text, BACKUP_INTERVAL_DAYS)?,
            Name::BackupRetentionDays => self.backup_retention_days = days_in(text, BACKUP_RETENTION_DAYS)?,
            Name::AuthenticationMethod => self.authentication_method = word(text, "none, forms or external")?,
            Name::AuthenticationRequired => {
                self.authentication_required = word(text, "enabled or disabledForLocalAddresses")?
            }
            Name::AllowedHosts => self.allowed_hosts = allowed_hosts(text)?,
            Name::TrustCgnatIpAddresses => self.trust_cgnat_ip_addresses = boolean(text)?,
            Name::OfferBlocklistedDefinitions => self.offer_blocklisted_definitions = boolean(text)?,
        }
        Ok(())
    }

    /// `name`'s value as text, as [`Values::set`] reads it back.
    pub fn text(&self, name: Name) -> String {
        match name {
            Name::DeadlineSeconds => self.deadline_s.to_string(),
            Name::CertificateValidation => self.certificate_validation.word().to_string(),
            Name::Listen => self.listen.to_string(),
            Name::UrlBase => self.url_base.clone(),
            Name::GlobalProxy => self.global_proxy.as_ref().map_or_else(String::new, crate::proxy::Global::text),
            Name::DefinitionsUrl => self.definitions_url.clone(),
            Name::HistoryDays => self.history_days.to_string(),
            Name::LogLevel => self.log_level.word().to_string(),
            Name::BackupFolder => self.backup_folder.clone(),
            Name::BackupIntervalDays => self.backup_interval_days.to_string(),
            Name::BackupRetentionDays => self.backup_retention_days.to_string(),
            Name::AuthenticationMethod => self.authentication_method.word().to_string(),
            Name::AuthenticationRequired => self.authentication_required.word().to_string(),
            Name::AllowedHosts => self.allowed_hosts.join(","),
            Name::TrustCgnatIpAddresses => self.trust_cgnat_ip_addresses.to_string(),
            Name::OfferBlocklistedDefinitions => self.offer_blocklisted_definitions.to_string(),
        }
    }

    /// The folder scheduled backups go to, for the data directory `data_dir`.
    pub fn backup_dir(&self, data_dir: &std::path::Path) -> std::path::PathBuf {
        if self.backup_folder.is_empty() {
            data_dir.join(crate::backup::scheduled::FOLDER)
        } else {
            data_dir.join(&self.backup_folder)
        }
    }

    pub fn deadline(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.deadline_s)
    }
}

/// One of an API enum's words (`T`'s own refusal, such as `basic`'s, kept), else `expected`.
fn word<T: serde::de::DeserializeOwned>(text: &str, expected: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(text.to_string())).map_err(|e| {
        let e = e.to_string();
        if e.starts_with("unknown variant") { format!("{text:?} is not {expected}") } else { e }
    })
}

/// `allowedHosts`' text: host names joined by `,` (spaces around them dropped, letter case
/// aside, each once), at most [`ALLOWED_HOSTS_MAX`]; a name is letters, digits, `-` and `.`, as
/// `Host` names it (no port, no address: an IP address is always taken).
fn allowed_hosts(text: &str) -> Result<Vec<String>, String> {
    let mut hosts: Vec<String> = Vec::new();
    for h in text.split(',').map(str::trim).filter(|h| !h.is_empty()) {
        let h = h.to_ascii_lowercase();
        if h.len() > 253
            || !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
            || h.starts_with('.')
            || h.contains("..")
        {
            return Err(format!("{h:?} is not a host name (letters, digits, - and ., no port)"));
        }
        if !hosts.contains(&h) {
            hosts.push(h);
        }
    }
    if hosts.len() > ALLOWED_HOSTS_MAX {
        return Err(format!("{} hosts are more than the {ALLOWED_HOSTS_MAX} taken", hosts.len()));
    }
    Ok(hosts)
}

/// A whole number of days within `range`.
fn days_in(text: &str, range: std::ops::RangeInclusive<u32>) -> Result<u32, String> {
    let d: u32 = text.parse().map_err(|_| format!("{text:?} is not a whole number of days"))?;
    if !range.contains(&d) {
        return Err(format!("{d} days is not between {} and {}", range.start(), range.end()));
    }
    Ok(d)
}

/// A URL base as served: `dredgr`, `/dredgr` and `/dredgr/` are `/dredgr`, `/` is none. It goes
/// into every download link and is matched against every request's path, so it takes the
/// characters a path segment takes unescaped (letters, digits, `-._~`) and no empty segment.
fn url_base(text: &str) -> Result<String, String> {
    let trimmed = text.trim_end_matches('/');
    let base = if trimmed.is_empty() || trimmed.starts_with('/') { trimmed.to_string() } else { format!("/{trimmed}") };
    if !base.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~/".contains(&b)) {
        return Err(format!("{text:?} holds a character other than letters, digits, -._~ and /"));
    }
    if base.contains("//") || base.split('/').any(|s| s == "." || s == "..") {
        return Err(format!("{text:?} has an empty, . or .. segment"));
    }
    Ok(base)
}

/// `true` or `false`, as the store and the API's JSON write them.
fn boolean(text: &str) -> Result<bool, String> {
    match text {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{text:?} is neither true nor false")),
    }
}

fn definitions_url(text: &str) -> Result<String, String> {
    let mut out: Vec<&str> = Vec::new();
    for url in text.split_ascii_whitespace() {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .ok_or_else(|| format!("{url:?} is not an http or https URL (empty: no download)"))?;
        if rest.is_empty() || rest.starts_with(['/', '?', '#']) || url.bytes().any(|b| b < b' ' || b == 0x7f) {
            return Err(format!("{url:?} has no host, or holds a control character"));
        }
        if out.contains(&url) {
            return Err(format!("{url:?} is listed twice"));
        }
        out.push(url);
    }
    Ok(out.join(" "))
}

/// The API key in effect: the one given at start (the config file's or `DREDGR_API_KEY`), else
/// the one an import stored.
pub fn api_key(given: Option<&str>, stored: Option<String>) -> Result<String, String> {
    match (given, stored) {
        (Some(k), _) => Ok(k.to_string()),
        (None, Some(k)) if !k.trim().is_empty() => Ok(k),
        _ => Err("no API key: set api_key in the config file or DREDGR_API_KEY (or run `dredgr import <backup.zip>` to take the key from a Prowlarr backup)".into()),
    }
}

/// How the user named the API key where `source` gave it (the file or the environment).
pub fn api_key_given_as(source: Source) -> &'static str {
    if source == Source::Environment { "DREDGR_API_KEY" } else { "the config file's api_key" }
}

/// The settings in effect: each value and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub values: Values,
    sources: [Source; Name::ALL.len()],
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { values: Values::default(), sources: [Source::Default; Name::ALL.len()] }
    }
}

impl Settings {
    pub fn source(&self, name: Name) -> Source {
        self.sources[name as usize]
    }

    /// Defaults; over them the store's values (by key, as text) for what is not given at start;
    /// over those what is given at start (`given`, each with its source, in order: a later one
    /// wins, `crate::config::ServiceConfig::settings`). A value that cannot be read is an error
    /// naming where it is, so a start does not go on with a setting other than the one written.
    pub fn resolve(given: &[(Name, String, Source)], stored: &[(String, String)]) -> Result<Settings, String> {
        let mut s = Settings::default();
        for (key, text) in stored {
            let Some(name) = Name::from_key(key) else {
                return Err(format!("the store holds a setting this dredgr does not know: {key:?}"));
            };
            if given.iter().any(|(n, _, _)| *n == name) {
                continue;
            }
            s.set(name, text, Source::Api).map_err(|why| format!("the store's setting {key}: {why}; set {} in the config file (or {} or {}), which wins over the store", name.file_key(), name.env_key(), name.flag()))?;
        }
        for (name, text, source) in given {
            s.set(*name, text, *source).map_err(|why| format!("{}: {why}", name.given_as(*source)))?;
        }
        Ok(s)
    }

    pub fn set(&mut self, name: Name, text: &str, source: Source) -> Result<(), String> {
        self.values.set(name, text)?;
        self.sources[name as usize] = source;
        Ok(())
    }

    /// `name` back to its default (its stored value deleted).
    pub fn reset(&mut self, name: Name) {
        let default = Values::default();
        self.values.set(name, &default.text(name)).expect("a default is a value");
        self.sources[name as usize] = Source::Default;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The file wins over the store, the store over the default; each says where it is from.
    #[test]
    fn the_file_wins_then_the_store_then_the_default() {
        let file = vec![(Name::DeadlineSeconds, "30".to_string(), Source::File)];
        let stored = texts(&[("deadlineSeconds", "60"), ("urlBase", "/x"), ("certificateValidation", "disabled")]);
        let s = Settings::resolve(&file, &stored).expect("resolves");
        assert_eq!(
            s.values,
            Values {
                deadline_s: 30,
                certificate_validation: Validation::Disabled,
                listen: "127.0.0.1:9696".parse().unwrap(),
                url_base: "/x".into(),
                global_proxy: None,
                definitions_url: crate::upstream::DEFAULT_URL.into(),
                history_days: 30,
                log_level: crate::log::Level::Info,
                backup_folder: String::new(),
                backup_interval_days: 7,
                backup_retention_days: 28,
                ..Values::default()
            }
        );
        let sources: Vec<Source> = Name::ALL.iter().map(|&n| s.source(n)).collect();
        assert_eq!(
            sources,
            [
                Source::File,
                Source::Api,
                Source::Default,
                Source::Api,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default,
                Source::Default
            ]
        );
        let s = Settings::resolve(&file, &texts(&[("deadlineSeconds", "nonsense")]))
            .expect("a stored value the file overrides is not read");
        assert_eq!(s.values.deadline_s, 30);
        let mut s = Settings::resolve(&[], &[]).expect("defaults");
        assert_eq!(s, Settings::default());
        s.set(Name::Listen, "[::]:8080", Source::Api).expect("set");
        s.reset(Name::Listen);
        assert_eq!(s, Settings::default());
    }

    /// What each setting takes, and that what is refused names the setting and where it is.
    #[test]
    fn each_setting_takes_what_it_says() {
        let mut v = Values::default();
        for (name, text, read) in [
            (Name::DeadlineSeconds, "1", "1"),
            (Name::DeadlineSeconds, "600", "600"),
            (Name::CertificateValidation, "disabledForLocalAddresses", "disabledForLocalAddresses"),
            (Name::Listen, "0.0.0.0:9697", "0.0.0.0:9697"),
            (Name::Listen, "[::1]:9696", "[::1]:9696"),
            (Name::UrlBase, "dredgr/", "/dredgr"),
            (Name::UrlBase, "/a.b/c-d~_e//", "/a.b/c-d~_e"),
            (Name::UrlBase, "/", ""),
            (Name::UrlBase, "", ""),
            (
                Name::GlobalProxy,
                r#"{"kind":"http","host":"proxy.lan","port":3128}"#,
                r#"{"kind":"http","host":"proxy.lan","port":3128,"bypass":[],"bypass_local":true}"#,
            ),
            (
                Name::GlobalProxy,
                r#"{"kind":"socks5","host":"::1","port":1080,"username":"u","password":"p","bypass":["*.example.org","192.168.1.*"],"bypass_local":false}"#,
                r#"{"kind":"socks5","host":"::1","port":1080,"username":"u","password":"p","bypass":["*.example.org","192.168.1.*"],"bypass_local":false}"#,
            ),
            (Name::GlobalProxy, "", ""),
            (Name::LogLevel, "warn", "warn"),
            (Name::LogLevel, "Trace", "debug"),
            (
                Name::DefinitionsUrl,
                "https://indexers.prowlarr.com/master/12/package.zip",
                "https://indexers.prowlarr.com/master/12/package.zip",
            ),
            (Name::DefinitionsUrl, "http://127.0.0.1:8080/defs.zip?x=1", "http://127.0.0.1:8080/defs.zip?x=1"),
            (Name::DefinitionsUrl, "", ""),
            (Name::DefinitionsUrl, " \n", ""),
            (Name::DefinitionsUrl, "https://a/p.zip\n", "https://a/p.zip"),
            (Name::DefinitionsUrl, "https://a/1.zip\n  http://b/2.zip?x=a,b ", "https://a/1.zip http://b/2.zip?x=a,b"),
            (Name::BackupFolder, "/mnt/nas/dredgr backups", "/mnt/nas/dredgr backups"),
            (Name::BackupFolder, "../backups", "../backups"),
            (Name::BackupFolder, "", ""),
            (Name::BackupIntervalDays, "0", "0"),
            (Name::BackupIntervalDays, "365", "365"),
            (Name::BackupRetentionDays, "1", "1"),
            (Name::BackupRetentionDays, "3650", "3650"),
            (Name::AuthenticationMethod, "forms", "forms"),
            (Name::AuthenticationMethod, "external", "external"),
            (Name::AuthenticationMethod, "none", "none"),
            (Name::AuthenticationRequired, "disabledForLocalAddresses", "disabledForLocalAddresses"),
            (Name::AuthenticationRequired, "enabled", "enabled"),
            (Name::AllowedHosts, " NAS.lan, dredgr ,,nas.lan,my-box.example.org", "nas.lan,dredgr,my-box.example.org"),
            (Name::AllowedHosts, "", ""),
            (Name::TrustCgnatIpAddresses, "true", "true"),
            (Name::TrustCgnatIpAddresses, "false", "false"),
            (Name::OfferBlocklistedDefinitions, "true", "true"),
            (Name::OfferBlocklistedDefinitions, "false", "false"),
        ] {
            v.set(name, text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(v.text(name), read, "{text}");
            let mut again = Values::default();
            again.set(name, &v.text(name)).expect("read back");
            assert_eq!(again.text(name), read);
        }
        let before = v.clone();
        for (name, text) in [
            (Name::DeadlineSeconds, "0"),
            (Name::DeadlineSeconds, "601"),
            (Name::DeadlineSeconds, "18446744073709551615"),
            (Name::DeadlineSeconds, "-5"),
            (Name::DeadlineSeconds, "9.5"),
            (Name::CertificateValidation, "Enabled"),
            (Name::CertificateValidation, ""),
            (Name::Listen, "127.0.0.1:0"),
            (Name::Listen, "localhost:9696"),
            (Name::Listen, "127.0.0.1"),
            (Name::UrlBase, "/a b"),
            (Name::UrlBase, "/a?b"),
            (Name::UrlBase, "/a%2Fb"),
            (Name::UrlBase, "/a//b"),
            (Name::UrlBase, "/a/../b"),
            (Name::UrlBase, "/ä"),
            (Name::GlobalProxy, "http://proxy.lan:3128"),
            (Name::GlobalProxy, r#"{"kind":"ftp","host":"p","port":1}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"p","port":0}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"http://p","port":8080}"#),
            (Name::GlobalProxy, r#"{"kind":"socks5","host":"p","port":1080,"username":"u"}"#),
            (Name::GlobalProxy, r#"{"kind":"socks4","host":"p","port":1080,"password":"x"}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"p","port":1,"bypass":["a b"]}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"p","port":1,"bypass":[""]}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"p","port":1,"bypass":["http://x"]}"#),
            (Name::GlobalProxy, r#"{"kind":"http","host":"p","port":1,"colour":"red"}"#),
            (Name::DefinitionsUrl, "ftp://a/p.zip"),
            (Name::DefinitionsUrl, "indexers.prowlarr.com/master/12/package.zip"),
            (Name::DefinitionsUrl, "https://"),
            (Name::DefinitionsUrl, "https:///p.zip"),
            (Name::DefinitionsUrl, "https://a/p q.zip"),
            (Name::DefinitionsUrl, "https://a/p.zip\u{7f}"),
            (Name::DefinitionsUrl, "https://a/1.zip https://b/2.zip https://a/1.zip"),
            (Name::DefinitionsUrl, "https://a/1.zip ftp://b/2.zip"),
            (Name::LogLevel, "verbose"),
            (Name::LogLevel, ""),
            (Name::BackupFolder, "/a\nb"),
            (Name::BackupFolder, "/a\u{0}b"),
            (Name::BackupIntervalDays, "366"),
            (Name::BackupIntervalDays, "-1"),
            (Name::BackupIntervalDays, "1.5"),
            (Name::BackupRetentionDays, "0"),
            (Name::BackupRetentionDays, "3651"),
            (Name::AuthenticationMethod, "basic"),
            (Name::AuthenticationMethod, "Forms"),
            (Name::AuthenticationMethod, ""),
            (Name::AuthenticationRequired, "disabled"),
            (Name::AllowedHosts, "nas.lan:9696"),
            (Name::AllowedHosts, "http://nas.lan"),
            (Name::AllowedHosts, "a b"),
            (Name::AllowedHosts, ".lan"),
            (Name::AllowedHosts, "a..lan"),
            (Name::TrustCgnatIpAddresses, "yes"),
            (Name::TrustCgnatIpAddresses, "True"),
            (Name::OfferBlocklistedDefinitions, "1"),
            (Name::OfferBlocklistedDefinitions, ""),
        ] {
            assert!(v.set(name, text).is_err(), "{name:?} {text:?} taken");
        }
        assert_eq!(v, before, "nothing changed by what was refused");
        let file = Settings::resolve(&[(Name::DeadlineSeconds, "0".into(), Source::File)], &[]).unwrap_err();
        assert!(file.starts_with("the config file's deadline_s: 0 s is not between 1 and 600 s"), "{file}");
        let env = Settings::resolve(&[(Name::UrlBase, "/a b".into(), Source::Environment)], &[]).unwrap_err();
        assert!(env.starts_with("DREDGR_URL_BASE: \"/a b\" holds a character"), "{env}");
        let flag = Settings::resolve(&[(Name::HistoryDays, "-1".into(), Source::Flag)], &[]).unwrap_err();
        assert!(flag.starts_with("--history-days: \"-1\" is not a whole number of days"), "{flag}");
        let stored = Settings::resolve(&[], &texts(&[("listen", "nowhere")])).unwrap_err();
        assert!(
            stored.starts_with("the store's setting listen: ")
                && stored.ends_with(
                    "set listen in the config file (or DREDGR_LISTEN or --listen), which wins over the store"
                ),
            "{stored}"
        );
        let unknown = Settings::resolve(&[], &texts(&[("color", "red")])).unwrap_err();
        assert!(unknown.contains("\"color\""), "{unknown}");
        let basic =
            Settings::resolve(&[(Name::AuthenticationMethod, "basic".into(), Source::Environment)], &[]).unwrap_err();
        assert!(basic.starts_with("DREDGR_AUTHENTICATION_METHOD: basic is no longer supported"), "{basic}");
        let other = Values::default().set(Name::AuthenticationMethod, "Forms").unwrap_err();
        assert_eq!(other, "\"Forms\" is not none, forms or external");
        let many = (0..=ALLOWED_HOSTS_MAX).map(|i| format!("h{i}")).collect::<Vec<_>>().join(",");
        assert!(Values::default().set(Name::AllowedHosts, &many).is_err());
    }

    /// Given at start: a flag over a variable over the file over the store, each
    /// fixed and saying where it is from. Every value given is checked, also one a later source
    /// overrides: a bad file value stops the start even when a flag sets the setting, so the
    /// file never holds a value that would stop a start once the flag is dropped.
    #[test]
    fn a_flag_wins_then_the_environment_then_the_file() {
        let given = vec![
            (Name::DeadlineSeconds, "30".to_string(), Source::File),
            (Name::Listen, "0.0.0.0:9696".to_string(), Source::File),
            (Name::DeadlineSeconds, "20".to_string(), Source::Environment),
            (Name::UrlBase, "/env".to_string(), Source::Environment),
            (Name::DeadlineSeconds, "10".to_string(), Source::Flag),
        ];
        let stored = texts(&[("deadlineSeconds", "60"), ("urlBase", "/x"), ("historyDays", "5")]);
        let s = Settings::resolve(&given, &stored).expect("resolves");
        assert_eq!(
            (s.values.deadline_s, s.values.listen.to_string(), s.values.url_base.as_str(), s.values.history_days),
            (10, "0.0.0.0:9696".to_string(), "/env", 5)
        );
        let sources: Vec<Source> =
            [Name::DeadlineSeconds, Name::Listen, Name::UrlBase, Name::HistoryDays, Name::LogLevel]
                .iter()
                .map(|&n| s.source(n))
                .collect();
        assert_eq!(sources, [Source::Flag, Source::File, Source::Environment, Source::Api, Source::Default]);
        assert_eq!(sources.iter().map(|s| s.fixed()).collect::<Vec<_>>(), [true, true, true, false, false]);
        let bad_file = vec![
            (Name::DeadlineSeconds, "0".to_string(), Source::File),
            (Name::DeadlineSeconds, "10".to_string(), Source::Flag),
        ];
        assert!(Settings::resolve(&bad_file, &[]).unwrap_err().starts_with("the config file's deadline_s"));
        assert_eq!(
            (Name::GlobalProxy.env_key(), Name::GlobalProxy.flag()),
            ("DREDGR_GLOBAL_PROXY".to_string(), "--global-proxy".to_string())
        );
    }

    /// The users' guide (`docs/user/configuration.md`) has a row for every setting with
    /// each of its names and its default, so a setting added or renamed without the guide
    /// fails here.
    #[test]
    fn the_configuration_guide_names_every_setting() {
        let guide = include_str!("../../../docs/user/configuration.md");
        let defaults = Values::default();
        for name in Name::ALL {
            let row = guide
                .lines()
                .find(|l| l.starts_with('|') && l.contains(&format!("| `{}` |", name.file_key())))
                .unwrap_or_else(|| panic!("no row for {}", name.file_key()));
            for text in [name.env_key(), name.flag(), name.key().to_string()] {
                assert!(row.contains(&format!("| `{text}` |")), "{}'s row lacks {text}: {row}", name.file_key());
            }
            let default = defaults.text(name);
            let shown = if default.is_empty() { "| none |".to_string() } else { format!("| `{default}` |") };
            assert!(row.contains(&shown), "{}'s row does not give the default {default:?}: {row}", name.file_key());
            let when = if name.live() { "| at once |" } else { "| next start |" };
            assert!(row.ends_with(when), "{}'s row does not say it takes effect {when}: {row}", name.file_key());
        }
        for given in ["`DREDGR_CONFIG`", "`--config`", "`DREDGR_DATA_DIR`", "`--data-dir`", "`DREDGR_API_KEY`"] {
            assert!(guide.contains(given), "the guide does not name {given}");
        }
    }

    #[test]
    fn names_are_one_to_one() {
        for n in Name::ALL {
            assert_eq!(Name::from_key(n.key()), Some(n));
            assert_eq!(Name::ALL[n as usize], n);
        }
        assert_eq!(Name::from_key("deadline_s"), None);
    }
}
