//! Health checks (API-c2, D-168): what keeps dredgr, an indexer or a definition from working, as
//! a list of issues, empty when nothing does. Worked out when asked, from what dredgr already
//! holds (the back-offs, the store's writer) and the definition folders (read as the definitions
//! list reads them: the first answer after a start reads every file, later ones a stat each).

use std::sync::Arc;

use super::indexers::{blocking, by_id};
use super::{Call, Problem};
use crate::openapi::{api_enum, api_object};

/// How long an indexer fails before its failure is an error, not a warning: as long as the *arr
/// apps' own check waits ("for more than 6 hours", the message Sonarr and Prowlarr show).
pub const FAILING_LONG_S: i64 = 6 * 3600;

api_enum! {
    /// Which check found the issue.
    pub enum HealthCheck {
        /// dredgr's store has stopped: nothing that changes is saved (indexers, sessions).
        StoreStopped = "storeStopped",
        /// Indexers whose definition file is missing or refused by dredgr's loader: they cannot
        /// search at all.
        IndexerDefinitionUnusable = "indexerDefinitionUnusable",
        /// Indexers failing for 6 hours or more: their last request to the site failed, and none
        /// has worked since.
        IndexersFailingLong = "indexersFailingLong",
        /// Indexers failing: their last request to the site failed, and none has worked since.
        /// While one is in back-off, its searches are answered at once with the back-off notice
        /// the apps understand; its `status` says why it failed.
        IndexersFailing = "indexersFailing",
        /// Files in the definition folders that dredgr's loader refuses: not offered
        /// (`/definition-files` says why).
        DefinitionsRefused = "definitionsRefused",
    }
}

api_enum! {
    /// How much the issue matters.
    pub enum HealthLevel {
        /// Worth knowing; nothing a user relies on is affected.
        Notice = "notice",
        /// Something works less well than it should.
        Warning = "warning",
        /// Something does not work.
        Error = "error",
    }
}

api_object! {
    /// Something that keeps dredgr, an indexer or a definition from working.
    pub struct HealthIssue {
        pub check: HealthCheck,
        pub level: HealthLevel,
        /// What is wrong, in a sentence that names what it concerns.
        pub message: String,
        /// The indexers it concerns, by id; empty when it concerns none.
        pub indexers: Vec<u32>,
        /// The definitions it concerns, by id; empty when it concerns none.
        pub definitions: Vec<String>,
    }
}

fn issue(check: HealthCheck, level: HealthLevel, message: String, indexers: Vec<u32>, definitions: Vec<String>) -> HealthIssue {
    HealthIssue { check, level, message, indexers, definitions }
}

/// Indexers by name, as a message lists them.
fn names(of: &[(u32, String)]) -> String {
    of.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ")
}

pub(super) async fn health_checks(call: Call) -> Result<Vec<HealthIssue>, Problem> {
    let mut issues = Vec::new();
    if call.state.system.store.as_ref().is_some_and(|s| !s.running()) {
        issues.push(issue(HealthCheck::StoreStopped, HealthLevel::Error, "The store has stopped: changes are not saved. dredgr's log says why; restart dredgr.".into(), Vec::new(), Vec::new()));
    }
    let all = by_id(&call);
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let paths: Vec<(u32, std::path::PathBuf)> = all.iter().filter_map(|ix| ix.cfg.definition.clone().map(|p| (ix.id, p))).collect();
    let (unusable, refused) = blocking(move || {
        let unusable: Vec<u32> = paths.iter().filter(|(_, p)| catalogue.describe(p).is_err()).map(|(id, _)| *id).collect();
        let refused: Vec<String> = catalogue.files().into_iter().filter(|f| matches!(f.state, crate::catalogue::FileState::Refused(_))).map(|f| f.id).collect();
        (unusable, refused)
    })
    .await?;

    let named = |ids: &mut dyn Iterator<Item = &Arc<crate::indexer::Indexer>>| -> Vec<(u32, String)> { ids.map(|ix| (ix.id, ix.name.clone())).collect() };
    let broken = named(&mut all.iter().filter(|ix| unusable.contains(&ix.id)));
    if !broken.is_empty() {
        let message = format!("Indexers that cannot search, their definition file missing or refused: {}.", names(&broken));
        issues.push(issue(HealthCheck::IndexerDefinitionUnusable, HealthLevel::Error, message, broken.iter().map(|b| b.0).collect(), Vec::new()));
    }
    // Failing since when, for the indexers whose definition can be used (the others are above).
    let now = crate::indexer::unix_now();
    let since = |ix: &crate::indexer::Indexer| if unusable.contains(&ix.id) { None } else { ix.status(now).failing_since };
    let long = named(&mut all.iter().filter(|ix| since(ix).is_some_and(|t| now - t >= FAILING_LONG_S)));
    let failing = named(&mut all.iter().filter(|ix| since(ix).is_some_and(|t| now - t < FAILING_LONG_S)));
    if !long.is_empty() {
        let message = format!("Indexers failing for 6 hours or more: {}.", names(&long));
        issues.push(issue(HealthCheck::IndexersFailingLong, HealthLevel::Error, message, long.iter().map(|b| b.0).collect(), Vec::new()));
    }
    if !failing.is_empty() {
        // Every indexer failing (or unusable): no search can find anything.
        let every = failing.len() + long.len() + broken.len() == all.len();
        let (level, message) = if every { (HealthLevel::Error, format!("Indexers failing: {}; no indexer works.", names(&failing))) } else { (HealthLevel::Warning, format!("Indexers failing: {}.", names(&failing))) };
        issues.push(issue(HealthCheck::IndexersFailing, level, message, failing.iter().map(|b| b.0).collect(), Vec::new()));
    }
    if !refused.is_empty() {
        let message = format!("Definition files dredgr's loader refuses, so they are not offered: {}.", refused.join(", "));
        issues.push(issue(HealthCheck::DefinitionsRefused, HealthLevel::Notice, message, Vec::new(), refused));
    }
    Ok(issues)
}
