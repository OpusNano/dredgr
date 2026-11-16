//! Service configuration, read once at start.
//!
//! Interim form (2026-11-11): one JSON file holds the service settings and the configured
//! indexers. The design keeps indexers in the database, managed through the API
//! (`docs/DESIGN.md` 3.6); until those exist, this file is how the bench, the comparison harness
//! and early users configure dredgr.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// Address and port to listen on; Prowlarr's port by default, so apps need no change.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// The API key the apps send (`apikey=` or `X-Api-Key`).
    pub api_key: String,
    /// Where dredgr keeps its state (the download-link key, for now).
    pub data_dir: PathBuf,
    /// A path prefix when dredgr sits behind a reverse proxy under a sub-path (`/dredgr`).
    #[serde(default)]
    pub url_base: String,
    /// How long a feed request may take before dredgr answers with a failure (D-024).
    #[serde(default = "default_deadline_s")]
    pub deadline_s: u64,
    #[serde(default)]
    pub indexers: Vec<IndexerConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexerConfig {
    pub id: u32,
    pub name: String,
    /// The definition's YAML file; or, for a site that speaks Torznab itself, `torznab`
    /// (exactly one of the two).
    #[serde(default)]
    pub definition: Option<PathBuf>,
    /// A Generic Torznab indexer: the site answers the Torznab API, so searches are passed
    /// through instead of run by a definition (D-138, D-139).
    #[serde(default)]
    pub torznab: Option<TorznabConfig>,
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
}

/// A Generic Torznab indexer's own settings (Prowlarr's names in brackets).
#[derive(Debug, Default, Deserialize)]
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

fn default_api_path() -> String {
    "/api".to_string()
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 9696))
}

fn default_deadline_s() -> u64 {
    95
}

impl ServiceConfig {
    pub fn load(path: &std::path::Path) -> Result<ServiceConfig, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut c: ServiceConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if c.api_key.trim().is_empty() {
            return Err(format!("{}: api_key is empty", path.display()));
        }
        let mut ids: Vec<u32> = c.indexers.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        if let Some(w) = ids.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("{}: indexer id {} is used twice", path.display(), w[0]));
        }
        let base = c.url_base.trim_end_matches('/');
        c.url_base = if base.is_empty() || base.starts_with('/') { base.to_string() } else { format!("/{base}") };
        for i in &c.indexers {
            if i.definition.is_some() == i.torznab.is_some() {
                return Err(format!("{}: indexer {} needs either a definition or torznab settings", path.display(), i.id));
            }
        }
        // Relative definition paths are relative to the configuration file.
        if let Some(dir) = path.parent() {
            for d in c.indexers.iter_mut().filter_map(|i| i.definition.as_mut()) {
                if d.is_relative() {
                    *d = dir.join(&*d);
                }
            }
        }
        Ok(c)
    }

    pub fn deadline(&self) -> Duration {
        Duration::from_secs(self.deadline_s)
    }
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

    /// An indexer is a definition or a Torznab site, never both or neither; a Torznab one's API
    /// path is `/api` unless given.
    #[test]
    fn an_indexer_is_a_definition_or_a_torznab_site() {
        let c = load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "torznab": {"api_key": "s"}}, {"id": 2, "name": "b", "base_url": "http://y/", "definition": "b.yml"}"#).expect("loads");
        let tz = c.indexers[0].torznab.as_ref().expect("torznab");
        assert_eq!((tz.api_path.as_str(), tz.api_key.as_deref()), ("/api", Some("s")));
        assert!(c.indexers[1].definition.as_ref().is_some_and(|d| d.is_absolute() && d.ends_with("b.yml")));
        assert!(load(r#"{"id": 1, "name": "a", "base_url": "http://x/"}"#).is_err(), "neither");
        assert!(load(r#"{"id": 1, "name": "a", "base_url": "http://x/", "definition": "a.yml", "torznab": {}}"#).is_err(), "both");
    }
}
