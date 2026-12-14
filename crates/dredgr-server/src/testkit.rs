//! Fixtures the server's tests and `xtask`'s replays share. Not part of the public API.

pub mod site;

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

impl IndexerConfig {
    /// `IndexerConfig::test` as a Generic Torznab indexer named `name` with the default `/api` path.
    pub fn torznab_test(id: u32, name: impl Into<String>, base_url: impl Into<String>) -> Self {
        let generic =
            crate::config::TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        IndexerConfig { name: name.into(), torznab: Some(generic), ..Self::test(id, base_url) }
    }
}

impl crate::api::System {
    /// A system on `store` with its saver and `dir` as the data folder.
    pub fn stored(store: &crate::store::Store, dir: &std::path::Path) -> Self {
        Self {
            store: Some(store.clone()),
            saver: Some(crate::store::Saver::new(store.clone())),
            data_dir: dir.to_path_buf(),
            ..Self::default()
        }
    }
}

impl crate::api::State {
    /// A state with API key `k`, no URL base, the given request deadline and indexers, UTC, a
    /// fixed link key and the given system. Tests set what they care about with struct update syntax.
    pub fn test(
        deadline: std::time::Duration,
        indexers: std::collections::HashMap<u32, std::sync::Arc<crate::indexer::Indexer>>,
        system: crate::api::System,
    ) -> Self {
        Self {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: deadline.into(),
            config: crate::store::Current::new(crate::api::Snapshot { indexers }),
            hosts: Default::default(),
            zone: crate::tz::LocalZone::utc(),
            links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system,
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
