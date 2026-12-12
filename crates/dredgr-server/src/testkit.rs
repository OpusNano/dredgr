//! Fixtures the server's tests and `xtask`'s replays share. Not part of the public API.

use crate::config::IndexerConfig;

impl IndexerConfig {
    /// A definition-less, setting-less indexer named `x` at `base_url`, enabled, with the default
    /// sync profile and options. Tests set what they care about with struct update syntax.
    pub fn test(id: u32, base_url: impl Into<String>) -> Self {
        IndexerConfig {
            id,
            name: "x".into(),
            definition: None,
            torznab: None,
            native: None,
            newznab: None,
            base_url: base_url.into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: crate::store::apps::DEFAULT_PROFILE,
            options: Default::default(),
            source: Default::default(),
        }
    }
}

impl crate::store::webhooks::Webhook {
    /// A webhook with no name, address, credentials or tags that wants health issues and their
    /// end (errors only), not grabs.
    pub fn test() -> Self {
        Self {
            id: 0,
            name: String::new(),
            url: String::new(),
            put: false,
            username: String::new(),
            password: String::new(),
            on_health_issue: true,
            include_health_warnings: false,
            on_health_restored: true,
            on_grab: false,
            tags: Vec::new(),
        }
    }
}

/// An empty folder `dredgr-<label>-<process id>` in the temp directory, made afresh: one left
/// by an earlier run is removed first. Labels must be unique among the tests that run together.
pub fn dir(label: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("dredgr-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("create the test folder");
    d
}
