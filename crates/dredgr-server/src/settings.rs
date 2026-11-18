//! The service settings (API-d2, D-173): what the config file, the store and the defaults say,
//! and which of them wins.
//!
//! A setting the config file sets is the file's: the API cannot change it (409), as for the
//! file's indexers (D-160 (2)). Otherwise the store's value (set through the API) applies, else
//! the default. The deadline and the certificate validation take effect at once (the request
//! path reads them through atomics, `api::Deadline` and `tls::Shared`); the address dredgr
//! listens on and its URL base at the next start. The data directory is the file's alone (the
//! store is in it); the API key is the file's, else the one an import stored ([`api_key`],
//! D-192), and never shown.
//!
//! Every value, the file's included, goes through [`Values::set`]: one place checks them.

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
}

impl Name {
    pub const ALL: [Name; 8] = [Name::DeadlineSeconds, Name::CertificateValidation, Name::Listen, Name::UrlBase, Name::GlobalProxy, Name::DefinitionsUrl, Name::HistoryDays, Name::LogLevel];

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
        }
    }

    pub fn from_key(key: &str) -> Option<Name> {
        Name::ALL.into_iter().find(|n| n.key() == key)
    }

    /// Whether a change takes effect at once; otherwise at the next start.
    pub fn live(self) -> bool {
        matches!(self, Name::DeadlineSeconds | Name::CertificateValidation | Name::GlobalProxy | Name::DefinitionsUrl | Name::HistoryDays | Name::LogLevel)
    }

    /// `value` (this setting's text) as a report may show it: the global proxy's password
    /// replaced by `********` (an import's report is printed and answered, D-225).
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
        /// Set through this API, kept in dredgr's store.
        Api = "api",
    }
}

/// The deadlines taken, in seconds. The apps stop waiting after 100 s (D-024), so a deadline
/// above that makes them time out instead of hearing of the failure; up to 600 s is taken (a
/// grab of a large file), more is a mistake, and 0 would fail every request unsent.
pub const DEADLINE_S: std::ops::RangeInclusive<u64> = 1..=600;

/// The days of history taken: 0 keeps everything (Prowlarr's "0 disables"); a hundred years is
/// past any use.
pub const HISTORY_DAYS: std::ops::RangeInclusive<u32> = 0..=36_500;

/// The settings' values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    /// How long a feed request may take before dredgr answers with a failure (D-024).
    pub deadline_s: u64,
    /// Which sites' certificates are checked (D-152).
    pub certificate_validation: Validation,
    /// Address and port to listen on; Prowlarr's port by default, so apps need no change.
    pub listen: SocketAddr,
    /// A path prefix when dredgr sits behind a reverse proxy under a sub-path (`/dredgr`):
    /// empty, or `/` and path segments, no `/` at the end.
    pub url_base: String,
    /// The proxy carrying the requests of indexers without a proxy of their own (PX-a3a,
    /// D-218); none by default. Its text is `crate::proxy::Global`'s, empty for none.
    pub global_proxy: Option<crate::proxy::Global>,
    /// Where the upstream definitions are downloaded from (DF-a1, D-229): a zip archive of
    /// `<id>.yml` files; empty: none are downloaded. Prowlarr's source by default.
    pub definitions_url: String,
    /// How many days of history are kept (HI-a1, D-257): Prowlarr's 30 by default (observed,
    /// its `historyCleanupDays`); 0 keeps everything.
    pub history_days: u32,
    /// How much is logged (OP-a2, D-260): `info` by default.
    pub log_level: crate::log::Level,
}

impl Default for Values {
    fn default() -> Values {
        Values { deadline_s: 95, certificate_validation: Validation::Enabled, listen: SocketAddr::from(([127, 0, 0, 1], 9696)), url_base: String::new(), global_proxy: None, definitions_url: crate::upstream::DEFAULT_URL.to_string(), history_days: 30, log_level: crate::log::Level::Info }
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
                self.certificate_validation = serde_json::from_value(serde_json::Value::String(text.to_string())).map_err(|_| format!("{text:?} is not enabled, disabledForLocalAddresses or disabled"))?;
            }
            Name::Listen => {
                let a: SocketAddr = text.parse().map_err(|_| format!("{text:?} is not an address and port (127.0.0.1:9696, [::]:9696)"))?;
                if a.port() == 0 {
                    return Err("port 0 would be a different port at every start, unknown to the apps".into());
                }
                self.listen = a;
            }
            Name::UrlBase => self.url_base = url_base(text)?,
            Name::GlobalProxy => self.global_proxy = if text.is_empty() { None } else { Some(crate::proxy::Global::from_text(text)?) },
            Name::DefinitionsUrl => self.definitions_url = definitions_url(text)?,
            Name::HistoryDays => {
                let d: u32 = text.parse().map_err(|_| format!("{text:?} is not a whole number of days"))?;
                if !HISTORY_DAYS.contains(&d) {
                    return Err(format!("{d} days is not between {} and {}", HISTORY_DAYS.start(), HISTORY_DAYS.end()));
                }
                self.history_days = d;
            }
            Name::LogLevel => self.log_level = crate::log::Level::from_word(text).ok_or_else(|| format!("{text:?} is not error, warn, info or debug"))?,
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
        }
    }

    pub fn deadline(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.deadline_s)
    }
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

/// A definitions source: empty (none), or an `http` or `https` URL with a host and no spaces or
/// control characters (sent as written).
fn definitions_url(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).ok_or_else(|| format!("{text:?} is not an http or https URL (empty: no download)"))?;
    if rest.is_empty() || rest.starts_with(['/', '?', '#']) || text.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(format!("{text:?} has no host, or holds a space or a control character"));
    }
    Ok(text.to_string())
}

/// The API key in effect: the config file's, else the one an import stored (D-192).
pub fn api_key(file: Option<&str>, stored: Option<String>) -> Result<String, String> {
    match (file, stored) {
        (Some(k), _) => Ok(k.to_string()),
        (None, Some(k)) if !k.trim().is_empty() => Ok(k),
        _ => Err("no API key: set api_key in the config file, or import a Prowlarr backup (dredgr import <backup.zip> --config <file>), which brings Prowlarr's".into()),
    }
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

    /// Defaults; over them the store's values (by key, as text) for what the file does not set;
    /// over those the file's. A value either cannot read is an error naming where it is, so a
    /// start does not go on with a setting other than the one written.
    pub fn resolve(file: &[(Name, String)], stored: &[(String, String)]) -> Result<Settings, String> {
        let mut s = Settings::default();
        for (key, text) in stored {
            let Some(name) = Name::from_key(key) else {
                return Err(format!("the store holds a setting this dredgr does not know: {key:?}"));
            };
            if file.iter().any(|(n, _)| *n == name) {
                continue;
            }
            s.set(name, text, Source::Api).map_err(|why| format!("the store's setting {key}: {why}; set {} in the config file, which wins over the store", name.file_key()))?;
        }
        for (name, text) in file {
            s.set(*name, text, Source::File).map_err(|why| format!("the config file's {}: {why}", name.file_key()))?;
        }
        Ok(s)
    }

    /// Set `name` from `source`.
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
        let file = vec![(Name::DeadlineSeconds, "30".to_string())];
        let stored = texts(&[("deadlineSeconds", "60"), ("urlBase", "/x"), ("certificateValidation", "disabled")]);
        let s = Settings::resolve(&file, &stored).expect("resolves");
        assert_eq!(s.values, Values { deadline_s: 30, certificate_validation: Validation::Disabled, listen: "127.0.0.1:9696".parse().unwrap(), url_base: "/x".into(), global_proxy: None, definitions_url: crate::upstream::DEFAULT_URL.into(), history_days: 30, log_level: crate::log::Level::Info });
        let sources: Vec<Source> = Name::ALL.iter().map(|&n| s.source(n)).collect();
        assert_eq!(sources, [Source::File, Source::Api, Source::Default, Source::Api, Source::Default, Source::Default, Source::Default, Source::Default]);
        // A stored value the file overrides is not even read.
        let s = Settings::resolve(&file, &texts(&[("deadlineSeconds", "nonsense")])).expect("the file's");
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
            (Name::GlobalProxy, r#"{"kind":"http","host":"proxy.lan","port":3128}"#, r#"{"kind":"http","host":"proxy.lan","port":3128,"bypass":[],"bypass_local":true}"#),
            (Name::GlobalProxy, r#"{"kind":"socks5","host":"::1","port":1080,"username":"u","password":"p","bypass":["*.example.org","192.168.1.*"],"bypass_local":false}"#, r#"{"kind":"socks5","host":"::1","port":1080,"username":"u","password":"p","bypass":["*.example.org","192.168.1.*"],"bypass_local":false}"#),
            (Name::GlobalProxy, "", ""),
            (Name::LogLevel, "warn", "warn"),
            (Name::LogLevel, "Trace", "debug"),
            (Name::DefinitionsUrl, "https://indexers.prowlarr.com/master/12/package.zip", "https://indexers.prowlarr.com/master/12/package.zip"),
            (Name::DefinitionsUrl, "http://127.0.0.1:8080/defs.zip?x=1", "http://127.0.0.1:8080/defs.zip?x=1"),
            (Name::DefinitionsUrl, "", ""),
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
            (Name::DefinitionsUrl, "https://a/p.zip\n"),
            (Name::LogLevel, "verbose"),
            (Name::LogLevel, ""),
        ] {
            assert!(v.set(name, text).is_err(), "{name:?} {text:?} taken");
        }
        assert_eq!(v, before, "nothing changed by what was refused");
        let file = Settings::resolve(&[(Name::DeadlineSeconds, "0".into())], &[]).unwrap_err();
        assert!(file.starts_with("the config file's deadline_s: 0 s is not between 1 and 600 s"), "{file}");
        let stored = Settings::resolve(&[], &texts(&[("listen", "nowhere")])).unwrap_err();
        assert!(stored.starts_with("the store's setting listen: ") && stored.ends_with("set listen in the config file, which wins over the store"), "{stored}");
        let unknown = Settings::resolve(&[], &texts(&[("color", "red")])).unwrap_err();
        assert!(unknown.contains("\"color\""), "{unknown}");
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
