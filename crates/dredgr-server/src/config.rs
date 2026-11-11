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
    /// The definition's YAML file.
    pub definition: PathBuf,
    /// The site address to use (one of the definition's `links`, or another mirror).
    pub base_url: String,
    /// Settings by name, as text (`true`/`false` for checkboxes, commas for multi-selects).
    #[serde(default)]
    pub settings: Vec<(String, String)>,
    /// A fixed limit in seconds on each request to the site, instead of the one learned from
    /// its answers (P16); the service deadline still applies.
    #[serde(default)]
    pub request_timeout_s: Option<u64>,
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
        // Relative definition paths are relative to the configuration file.
        if let Some(dir) = path.parent() {
            for i in &mut c.indexers {
                if i.definition.is_relative() {
                    i.definition = dir.join(&i.definition);
                }
            }
        }
        Ok(c)
    }

    pub fn deadline(&self) -> Duration {
        Duration::from_secs(self.deadline_s)
    }
}
