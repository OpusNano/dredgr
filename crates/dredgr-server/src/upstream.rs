//! Definition refresh: the definitions of each source downloaded into the data directory, kept
//! there, and refreshed on a schedule.
//!
//! The setting `definitionsUrl` lists the sources in order (empty: none is downloaded). By
//! default dredgr reads the two projects that write the definitions straight from GitHub:
//! Prowlarr/Indexers first, then Jackett, whose files Prowlarr/Indexers copies once a day with
//! a script and a blocklist (`scripts/indexer-sync-v2.sh`, `scripts/blocklist.txt`); so the
//! definitions keep updating as long as either project lives. A source is an archive of one of
//! three shapes, told apart by what it holds:
//! - a flat zip of `<id>.yml` files (Prowlarr's `package.zip`,
//!   `https://indexers.prowlarr.com/master/12/package.zip`, the v12 files in place of the v11
//!   ones);
//! - GitHub's archive of Prowlarr/Indexers: `definitions/v<N>/` for the highest schema version
//!   dredgr reads ([`SCHEMAS`]), filled in from the lower ones, as `package.zip` is made. A higher
//!   version in the archive (a `v<N>` folder or `VERSIONS`' `MAX_VERSION`) is noticed, not read:
//!   the source's `note` says so. Its `scripts/blocklist.txt` is kept in the folder
//!   ([`BLOCKLIST`]);
//! - GitHub's archive of Jackett: `src/Jackett.Common/Definitions/<id>.yml`, less the ids
//!   Prowlarr/Indexers' blocklist names (those its script does not copy): the blocklist of a
//!   listed Prowlarr/Indexers source, else the copy here ([`BLOCKLIST_COPY`]), but for the few
//!   blocked for refusing Prowlarr's user agent ([`TAKEN_DESPITE_BLOCKLIST`]); all of them with
//!   the setting `offerBlocklistedDefinitions` (a change of it is noticed through
//!   [`Meta::blocklisted`]).
//!
//! Each source has its own folder, `<data directory>/definitions/<folder_name(url)>`, and its
//! own record beside it (`<folder>.json`: the source, its `ETag` and `Last-Modified`, sent back
//! as `If-None-Match` and `If-Modified-Since` so an unchanged archive is not downloaded again,
//! when it was last checked, how many files). A source is asked every 24 h (Prowlarr's task
//! interval, 1440 min, recorded in its `/api/v1/system/task`), through the global proxy unless it
//! bypasses the host (as Prowlarr's, recorded), under the certificate validation setting. The
//! sources due are asked together: one that fails or hangs holds up no other. Offline, a folder
//! is used as it is and its source asked again after 5 min, doubling up to the 24 h.
//!
//! The catalogue reads `definitions/custom` first, then the sources' folders in the listed
//! order: for an id that several hold, the first wins. A folder is mirrored from its archive: a
//! file is written only when its bytes changed (a temporary file, synced, then renamed over it),
//! so an unchanged definition keeps its modification time and nothing that reads it reads it
//! again; a file the archive no longer holds is removed. The whole archive is checked (every
//! file's CRC-32) before the folder changes; a damaged, empty or unreadable one changes nothing.
//! The record is written after the folder: a refresh cut short by a crash is done again at the
//! next start.
//!
//! A file the archive no longer holds that a configured indexer uses is kept: named in the
//! folder's `.dropped` (`catalogue::DROPPED`), it is no longer offered, while its indexers go on
//! reading it by their path, a restart included. After each refresh, an indexer of the store
//! whose downloaded file is not the one the folders offer for its id (dropped, or an earlier
//! folder now holds the id) runs the offered one instead ([`retarget`]); a dropped file goes once
//! no indexer uses it. A folder whose source is no longer listed (`definitions/upstream`, the
//! single folder of dredgr before 1.4, among them) is still read after the listed ones until each
//! listed source was asked once since the start; then its indexers move to the listed sources'
//! files and it goes, but for the files an indexer still needs that no source offers. A file a
//! refresh changed (or a user changed: a custom definition) is taken by the indexers that use it
//! at once ([`take_changed`], also on the idle sweep). "Refresh now" and each source's state are
//! the API's `/definition-refresh`.
//!
//! Nothing here runs on the request path or before the socket listens.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::import::zip;
use crate::transport::Transport;

/// Prowlarr/Indexers' repository on GitHub, its default branch.
pub const PROWLARR: &str = "https://codeload.github.com/Prowlarr/Indexers/zip/refs/heads/master";
/// Jackett's repository on GitHub, its default branch: the whole repository, as GitHub offers
/// no archive of one folder.
pub const JACKETT: &str = "https://codeload.github.com/Jackett/Jackett/zip/refs/heads/master";
/// The sources by default, in order: [`PROWLARR`], then [`JACKETT`].
pub const DEFAULT_URL: &str = "https://codeload.github.com/Prowlarr/Indexers/zip/refs/heads/master https://codeload.github.com/Jackett/Jackett/zip/refs/heads/master";
/// The schema versions read from Prowlarr/Indexers' archive, the highest first: those of
/// `package.zip`'s `12` (its v12 files over its v11 ones).
pub const SCHEMAS: [u32; 2] = [12, 11];
/// How often a source is asked (Prowlarr's 1440 min).
pub const EVERY_S: i64 = 24 * 3600;
/// The first wait after a failed download; doubled after each further one, up to [`EVERY_S`].
pub const RETRY_S: i64 = 5 * 60;
/// The whole download, connection included.
const LIMIT: Duration = Duration::from_secs(120);
/// Redirects followed (a release asset behind a redirect).
const REDIRECTS: usize = 5;
/// Bounds on what an archive may hold: definitions, one file's size, all of them (upstream:
/// 585 files, 3.7 MB, the largest under 64 kB).
const MAX_FILES: usize = 10_000;
pub(crate) const MAX_FILE: usize = 4 << 20;
const MAX_TOTAL: usize = 64 << 20;
/// The file of a Prowlarr/Indexers source's folder holding its `scripts/blocklist.txt`: the
/// Jackett ids it does not copy, one file name a line.
pub const BLOCKLIST: &str = ".blocklist";
/// Prowlarr/Indexers' `scripts/blocklist.txt` as of 2026-12-06, for when no listed source brings
/// it.
const BLOCKLIST_COPY: &[&str] = &[
    "uniongang.yml",
    "uniongangcookie.yml",
    "ygg-api.yml",
    "yggtorrent.yml",
    "yggcookie.yml",
    "yggtorrent-turbo.yml",
    "yggcookie-turbo.yml",
    "u2p.yml",
    "sharewood.yml",
    "anirena.yml",
    "torrentgalaxy.yml",
    "scenelinks.yml",
    "therarbg.yml",
    "ildragonero.yml",
    "rutracker-ru.yml",
    "magnetz.yml",
    "tvchaosuk.yml",
    "torrentgalaxyclone.yml",
];
/// Jackett's definitions taken although Prowlarr/Indexers' blocklist names them: it blocked them
/// because the site refused user agents starting with `Prowlarr`, and dredgr identifies as
/// dredgr. `anirena` (Prowlarr/Indexers fa90b73, 2024-12), `rutracker-ru` (Prowlarr/Indexers#889)
/// and `magnetz` (Prowlarr/Indexers#900; Jackett's file has used the site's Torznab API, not the
/// refused page, since 2026-11). Each is replayed against Prowlarr in the corpus recording.
pub const TAKEN_DESPITE_BLOCKLIST: &[&str] = &["anirena.yml", "magnetz.yml", "rutracker-ru.yml"];

/// The blocklist `names` without [`TAKEN_DESPITE_BLOCKLIST`].
fn blocked_by(names: impl Iterator<Item = String>) -> HashSet<String> {
    names.filter(|n| !TAKEN_DESPITE_BLOCKLIST.contains(&n.as_str())).collect()
}

/// The sources a `definitionsUrl` lists, in order (the setting keeps them apart by spaces).
pub fn sources(text: &str) -> impl Iterator<Item = &str> {
    text.split_ascii_whitespace()
}

/// The folder holding the definitions downloaded: the user's own (`custom`) and one per source.
pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("definitions")
}

/// The name of `url`'s folder: its host and path, letters, digits, `.` and `_` kept and the rest
/// one `-`, cut at 60 bytes, then `-` and 8 hex digits of a hash of the whole URL (two sources
/// never share a folder, and none is `custom` or hidden).
pub fn folder_name(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let mut slug = String::new();
    for c in rest.chars() {
        if slug.len() >= 60 {
            break;
        }
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let fnv1a_32 = url.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    format!("{}-{fnv1a_32:08x}", slug.trim_matches(['-', '.']))
}

/// The folder `url`'s definitions are kept in.
pub fn dir(data_dir: &Path, url: &str) -> PathBuf {
    root(data_dir).join(folder_name(url))
}

/// The folders of the sources `text` lists, in its order.
pub fn dirs(data_dir: &Path, text: &str) -> Vec<PathBuf> {
    sources(text).map(|u| dir(data_dir, u)).collect()
}

/// The folders the catalogue reads after `definitions/custom`: the listed sources' in order,
/// then those of sources no longer listed that are still there (by name).
pub fn catalogue_dirs(data_dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut out = dirs(data_dir, text);
    out.extend(retired(data_dir, text));
    out
}

/// Whether `folder` (in `definitions/`) is one dredgr downloads into: it has a record beside it,
/// or it is `upstream`, the single folder of dredgr before 1.4. A folder of the user's own there
/// (one the config file names) is neither, and left alone.
fn ours(folder: &Path) -> bool {
    meta_path(folder).is_file() || folder.file_name().is_some_and(|n| n == "upstream")
}

/// The folders of `definitions/` dredgr downloaded into for sources no longer listed, by name.
pub fn retired(data_dir: &Path, text: &str) -> Vec<PathBuf> {
    let listed = dirs(data_dir, text);
    let custom = crate::config::custom_dir(data_dir);
    let mut out: Vec<PathBuf> = std::fs::read_dir(root(data_dir))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| *p != custom && !listed.contains(p) && ours(p))
        .collect();
    out.sort_unstable();
    out
}

/// Whether `path` lies in a folder a source's definitions are downloaded into (not
/// `definitions/custom`, nor a folder of the user's own).
pub fn downloaded(data_dir: &Path, path: &Path) -> bool {
    let Some(folder) = path.parent() else { return false };
    folder.parent() == Some(root(data_dir).as_path()) && folder != crate::config::custom_dir(data_dir) && ours(folder)
}

/// Mark `folder` as one dredgr downloads into when nothing does yet (a restore put files there):
/// a record of no source, so the folder's source, listed, is asked again and records itself.
pub fn claim(folder: &Path) -> std::io::Result<()> {
    if ours(folder) { Ok(()) } else { write_meta(folder, &Meta::default()) }
}

/// The record of `folder`: `<its whole name>.json` beside it (a source's folder name holds dots).
fn meta_path(folder: &Path) -> PathBuf {
    beside(folder, ".json")
}

fn beside(folder: &Path, suffix: &str) -> PathBuf {
    let mut name = folder.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// What the last complete refresh of a source left: written after its folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// The source the folder holds.
    pub url: String,
    /// The source's `ETag` and `Last-Modified`, sent back as `If-None-Match` and
    /// `If-Modified-Since`.
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// When the source was last asked successfully (Unix seconds).
    pub checked: i64,
    /// How many definitions the folder holds.
    pub files: usize,
    /// What the archive holds that dredgr does not read (a newer schema version).
    pub note: Option<String>,
    /// For a Jackett archive, whether the definitions Prowlarr/Indexers' blocklist names were
    /// taken (the setting `offerBlocklistedDefinitions` then); none for an archive of another
    /// shape. When the setting no longer says the same, the source is due at once and asked
    /// unconditionally: its unchanged archive must be read again.
    pub blocklisted: Option<bool>,
}

/// `url`'s record in `data_dir`, if there is a readable one of that source.
pub fn read_meta(data_dir: &Path, url: &str) -> Option<Meta> {
    read_meta_at(&dir(data_dir, url)).filter(|m| m.url == url)
}

/// The record of the folder `folder`, if there is a readable one.
pub fn read_meta_at(folder: &Path) -> Option<Meta> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(meta_path(folder)).ok()?).ok()?;
    let text = |k: &str| match &v[k] {
        serde_json::Value::Null => Some(None),
        l => l.as_str().map(|s| Some(s.to_string())),
    };
    Some(Meta {
        url: v["url"].as_str()?.to_string(),
        etag: text("etag")?,
        last_modified: text("last_modified")?,
        checked: v["checked"].as_i64()?,
        files: usize::try_from(v["files"].as_u64()?).ok()?,
        note: text("note")?,
        blocklisted: v["blocklisted"].as_bool(),
    })
}

fn write_meta(folder: &Path, meta: &Meta) -> std::io::Result<()> {
    let path = meta_path(folder);
    let tmp = beside(folder, ".json.new");
    let v = serde_json::json!({ "url": meta.url, "etag": meta.etag, "last_modified": meta.last_modified, "checked": meta.checked, "files": meta.files, "note": meta.note, "blocklisted": meta.blocklisted });
    write_synced(&tmp, v.to_string().as_bytes())?;
    std::fs::rename(&tmp, &path)
}

/// What a refresh did to a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    /// Definitions the archive holds (blocked ones aside).
    pub files: usize,
    /// Of those, written because they were new or changed.
    pub written: usize,
    /// Removed: the archive holds them no more and no indexer uses them.
    pub removed: usize,
    /// Kept: the archive holds them no more, but an indexer uses them (no longer offered).
    pub kept: usize,
    /// Entries of the archive that are not a definition taken (`schema.json`, folders, the rest of
    /// a repository).
    pub skipped: usize,
    /// Definitions not taken because Prowlarr/Indexers' blocklist names them (Jackett's).
    pub blocked: usize,
}

/// What a refresh found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// The source answered that nothing changed since the last download.
    Unchanged,
    Installed(Installed),
}

/// The state of the refresh since the start, and the bell that wakes it (a changed setting).
#[derive(Debug, Default)]
pub struct Refresh {
    wake: tokio::sync::Notify,
    /// Each source's, by URL.
    status: Mutex<HashMap<String, Status>>,
    /// Held by the round under way: the schedule's and the API's "refresh now" one at a time.
    running: tokio::sync::Mutex<()>,
}

/// A source's refresh state since the start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// When the source was last asked (Unix seconds).
    pub last_try: Option<i64>,
    /// What the last successful ask did.
    pub last_done: Option<Done>,
    /// Failed asks since the last successful one, and the last one's reason.
    pub failures: u32,
    pub error: Option<String>,
}

impl Refresh {
    /// Look again at the setting and the schedule now (the setting changed).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// `url`'s state since the start (none yet: the default).
    pub fn status(&self, url: &str) -> Status {
        self.status.lock().expect("refresh status").get(url).cloned().unwrap_or_default()
    }

    fn record(&self, url: &str, f: impl FnOnce(&mut Status)) -> Status {
        let mut all = self.status.lock().expect("refresh status");
        let s = all.entry(url.to_string()).or_default();
        f(s);
        s.clone()
    }
}

/// When a source is next asked (Unix seconds), from its record, whether its folder is there, its
/// failures since the last success and the setting `offerBlocklistedDefinitions`.
pub fn due(meta: Option<&Meta>, folder: bool, status: &Status, offer: bool) -> i64 {
    let scheduled = match meta {
        Some(m) if folder && current(m, offer) => m.checked.saturating_add(EVERY_S),
        _ => i64::MIN,
    };
    match (status.failures, status.last_try) {
        (n, Some(at)) if n > 0 => scheduled.max(at.saturating_add(retry_after(n))),
        _ => scheduled,
    }
}

/// Whether the folder `meta` records was filled as the setting `offerBlocklistedDefinitions`
/// (`offer`) asks.
fn current(meta: &Meta, offer: bool) -> bool {
    meta.blocklisted.is_none_or(|b| b == offer)
}

/// The wait after `n` failed asks in a row: 5 min, doubled each time, at most 24 h.
pub fn retry_after(n: u32) -> i64 {
    RETRY_S.saturating_mul(1i64 << n.saturating_sub(1).min(20)).min(EVERY_S)
}

/// The sources the setting lists now.
fn listed(state: &crate::api::State) -> String {
    state.system.settings.lock().expect("settings lock").values.definitions_url.clone()
}

/// The setting `offerBlocklistedDefinitions` now.
fn offered(state: &crate::api::State) -> bool {
    state.system.settings.lock().expect("settings lock").values.offer_blocklisted_definitions
}

/// The refresh, for as long as dredgr runs: on the schedule, or when woken.
pub async fn run(state: Arc<crate::api::State>) {
    let sys = &state.system;
    loop {
        let text = listed(&state);
        let Some(first) = sources(&text).map(|u| next(&state, u)).min() else {
            sys.definitions.wake.notified().await;
            continue;
        };
        let wait = first.saturating_sub(state.now());
        if wait > 0 {
            let _ = tokio::time::timeout(Duration::from_secs(wait as u64), sys.definitions.wake.notified()).await;
            continue;
        }
        round(&state, None, &text, true).await;
    }
}

/// When `url` is next asked (Unix seconds), by its record, its folder and its failures.
pub fn next(state: &crate::api::State, url: &str) -> i64 {
    let sys = &state.system;
    due(
        read_meta(&sys.data_dir, url).as_ref(),
        dir(&sys.data_dir, url).is_dir(),
        &sys.definitions.status(url),
        offered(state),
    )
}

/// Ask the sources `text` lists now (`when_due`: those still due once the round under way, if
/// any, has ended), together, through the apps' transport; record each outcome, move the
/// indexers to the files the folders now offer, and have those whose definition changed take
/// it. Answers each source's state after, in the listed order.
pub fn once<'a>(state: &'a Arc<crate::api::State>, text: &'a str, when_due: bool) -> Round<'a> {
    Box::pin(round(state, None, text, when_due))
}

/// [`once`] at once (not only when due), one source after another through `via` rather than
/// the apps' transport: an import asks with the certificate validation and global proxy it
/// brings.
pub fn once_via<'a>(state: &'a Arc<crate::api::State>, via: &'a Transport, text: &'a str) -> Round<'a> {
    Box::pin(round(state, Some(via), text, false))
}

/// A round under way: each listed source's state after it, in order.
pub type Round<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Vec<(String, Status)>> + Send + 'a>>;

async fn round(
    state: &Arc<crate::api::State>,
    via: Option<&Transport>,
    text: &str,
    when_due: bool,
) -> Vec<(String, Status)> {
    let sys = &state.system;
    let running = sys.definitions.running.lock().await;
    let urls: Vec<String> =
        sources(text).map(str::to_string).filter(|u| !when_due || next(state, u) <= state.now()).collect();
    let mut changed = false;
    match via {
        Some(via) => {
            for url in &urls {
                changed |= ask(state, via, url).await;
            }
        }
        None => {
            let mut asks = tokio::task::JoinSet::new();
            for url in urls {
                let st = Arc::clone(state);
                asks.spawn(async move { ask(&st, &st.system.apps, &url).await });
            }
            while let Some(done) = asks.join_next().await {
                changed |= done.unwrap_or(false);
            }
        }
    }
    tidy(state, &listed(state)).await;
    drop(running);
    if changed {
        take_changed(state).await;
    }
    sources(text).map(|u| (u.to_string(), sys.definitions.status(u))).collect()
}

/// Ask `url` through `via` and record the outcome. Whether a file of its folder was written.
async fn ask(state: &Arc<crate::api::State>, via: &Transport, url: &str) -> bool {
    let sys = &state.system;
    let meta = read_meta(&sys.data_dir, url);
    let folder = dir(&sys.data_dir, url).is_dir();
    let now = state.now();
    let done = refresh(state, via, url, meta.as_ref(), now).await;
    sys.definitions.record(url, |status| {
        status.last_try = Some(now);
        match &done {
            Ok(done) => {
                if let Done::Installed(i) = done {
                    crate::log!(Info, "definitions: {} from {url} ({} written, {} removed, {} kept for the indexers using them, {} blocked)", i.files, i.written, i.removed, i.kept, i.blocked);
                }
                *status = Status { last_try: Some(now), last_done: Some(*done), failures: 0, error: None };
            }
            Err(why) => {
                status.failures = status.failures.saturating_add(1);
                let kept = meta.as_ref().filter(|_| folder).map_or_else(|| "none downloaded yet".to_string(), |m| format!("the {} downloaded before stay in use", m.files));
                crate::log!(Warn, "definitions: {url}: {why}; {kept}; tried again in {} min", retry_after(status.failures) / 60);
                status.error = Some(why.clone());
            }
        }
    });
    matches!(done, Ok(Done::Installed(i)) if i.written > 0)
}

/// After a round: the catalogue reads the listed sources' folders and those still there of
/// sources no longer listed; the store's indexers move to the files the folders offer for their
/// ids ([`retarget`]); once each listed source was asked since the start (or holds a download),
/// the folders of sources no longer listed go, but for the files an indexer still needs; and the
/// files a source dropped that no indexer uses any more go. How many indexers moved.
async fn tidy(state: &Arc<crate::api::State>, text: &str) -> usize {
    let sys = &state.system;
    let data_dir = sys.data_dir.clone();
    sys.catalogue.set_sources(&data_dir, catalogue_dirs(&data_dir, text));
    let moved = retarget(state).await;
    let asked = sources(text).all(|u| {
        sys.definitions.status(u).last_try.is_some()
            || (read_meta(&data_dir, u).is_some() && dir(&data_dir, u).is_dir())
    });
    let (st, text) = (Arc::clone(state), text.to_string());
    let tidied = tokio::task::spawn_blocking(move || {
        // Under the edit lock: no indexer is made on a file between the look at what is used and
        // its removal (an API change checks its file is there under the lock).
        let _edit = st.system.edit.blocking_lock();
        let old = if asked && sources(&text).next().is_some() { retired(&data_dir, &text) } else { Vec::new() };
        for folder in &old {
            let used = used_in(&st, folder);
            match settle_dropped(folder, Some(&HashSet::new()), &|n| used.contains(n)) {
                Ok((removed, 0)) => {
                    let _ = std::fs::remove_dir_all(folder);
                    let _ = std::fs::remove_file(meta_path(folder));
                    crate::log!(
                        Info,
                        "definitions: {} removed, its source no longer listed ({removed} file(s))",
                        folder.display()
                    );
                }
                Ok((_, kept)) => crate::log!(
                    Info,
                    "definitions: {} keeps {kept} file(s) indexers use that no listed source offers",
                    folder.display()
                ),
                Err(why) => crate::log!(Warn, "definitions: {}: {why}", folder.display()),
            }
        }
        for folder in dirs(&data_dir, &text) {
            let used = used_in(&st, &folder);
            if let Err(why) = settle_dropped(&folder, None, &|n| used.contains(n)) {
                crate::log!(Warn, "definitions: {}: {why}", folder.display());
            }
        }
        st.system.catalogue.set_sources(&data_dir, catalogue_dirs(&data_dir, &text));
    })
    .await;
    if let Err(e) = tidied {
        crate::log!(Error, "definitions: tidying the folders panicked: {e}");
    }
    moved
}

/// Move every indexer of the store whose definition is a downloaded file that is not the one
/// the folders offer for its id (its source dropped it, an earlier folder now holds the id, or
/// its source is no longer listed) to the offered one, in the store and in the running indexer
/// (its session, back-off and counted uses carry over). An indexer of the config file names its
/// file itself and is left alone. How many moved.
pub async fn retarget(state: &Arc<crate::api::State>) -> usize {
    let sys = &state.system;
    let data_dir = sys.data_dir.clone();
    let on: Vec<(u32, PathBuf)> = state.config.with(|c| {
        c.indexers
            .values()
            .filter(|ix| ix.cfg.source == crate::config::Source::Api)
            .filter_map(|ix| ix.cfg.definition.clone().filter(|p| downloaded(&data_dir, p)).map(|p| (ix.id, p)))
            .collect()
    });
    if on.is_empty() {
        return 0;
    }
    let catalogue = Arc::clone(&sys.catalogue);
    let Ok(moves) = tokio::task::spawn_blocking(move || {
        on.into_iter()
            .filter_map(|(id, p)| {
                let offered = catalogue.find(p.file_stem()?.to_str()?)?;
                (offered.path != p).then(|| (id, p, offered.path.clone()))
            })
            .collect::<Vec<_>>()
    })
    .await
    else {
        return 0;
    };
    let mut renewed = Vec::new();
    let edit = sys.edit.lock().await;
    for (id, from, to) in moves {
        let Some(old) = state.indexer(id).filter(|ix| ix.cfg.definition.as_deref() == Some(from.as_path())) else {
            continue;
        };
        let path = to.display().to_string();
        if let Some(store) = &sys.store {
            let saved = store
                .call(move |c| {
                    c.execute(
                        "UPDATE indexer SET definition = ?2 WHERE id = ?1 AND kind = 'definition'",
                        rusqlite::params![id, path],
                    )
                })
                .await;
            if let Err(e) = saved {
                crate::log!(Warn, "indexer {id} ({}): cannot move it to {}: {e}", old.name, to.display());
                continue;
            }
        }
        let mut cfg = old.cfg.clone();
        cfg.definition = Some(to.clone());
        let ix = crate::native::indexers::build(state, cfg, Some(&old));
        crate::native::indexers::swap(state, id, Some(Arc::clone(&ix)));
        crate::log!(
            Info,
            "indexer {id} ({}): runs {} now, the file the folders offer for its definition (was {})",
            ix.name,
            to.display(),
            from.display()
        );
        renewed.push(ix);
    }
    drop(edit);
    for ix in &renewed {
        crate::native::indexers::compile(ix).await;
    }
    if !renewed.is_empty() {
        crate::sync::run::soon(state, crate::sync::run::Which::All);
    }
    renewed.len()
}

/// Make anew every indexer whose definition file changed since it was compiled, so it runs the
/// file as it is now (a refresh wrote it, a user edited it); its session, back-off and counted
/// uses carry over, as for a change through the API. Then the apps are synced (the categories
/// may have changed). How many were made anew.
pub fn take_changed(
    state: &Arc<crate::api::State>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = usize> + Send + '_>> {
    Box::pin(take_changed_now(state))
}

async fn take_changed_now(state: &Arc<crate::api::State>) -> usize {
    let definitions: Vec<Arc<crate::indexer::Indexer>> =
        state.config.with(|c| c.indexers.values().filter(|ix| !ix.is_generic()).cloned().collect());
    let changed: Vec<u32> = definitions.iter().filter(|ix| ix.definition_changed()).map(|ix| ix.id).collect();
    drop(definitions);
    if changed.is_empty() {
        return 0;
    }
    let mut renewed = Vec::new();
    {
        let _edit = state.system.edit.lock().await;
        for id in changed {
            let Some(old) = state.indexer(id).filter(|ix| ix.definition_changed()) else { continue };
            let ix = crate::native::indexers::build(state, old.cfg.clone(), Some(&old));
            crate::native::indexers::swap(state, id, Some(Arc::clone(&ix)));
            renewed.push(ix);
        }
    }
    for ix in &renewed {
        crate::log!(Info, "indexer {} ({}): its definition file changed; taken", ix.id, ix.name);
        crate::native::indexers::compile(ix).await;
    }
    if !renewed.is_empty() {
        crate::sync::run::soon(state, crate::sync::run::Which::All);
    }
    renewed.len()
}

/// Ask `url` through `via` for its archive (conditionally on the one its folder holds) and
/// mirror a new one into the folder, keeping the dropped files an indexer uses; then record it.
pub async fn refresh(
    state: &Arc<crate::api::State>,
    via: &Transport,
    url: &str,
    meta: Option<&Meta>,
    now: i64,
) -> Result<Done, String> {
    let st = Arc::clone(state);
    let settle: Settle = Box::new(move |folder, holds| {
        // Under the edit lock: no indexer is made on a file between the look at what is used and
        // its removal (an API change checks its file is there under the lock).
        let _edit = st.system.edit.blocking_lock();
        let used = used_in(&st, folder);
        settle_dropped(folder, holds, &|name| used.contains(name))
    });
    let blocked = (!offered(state)).then(|| blocklist(&state.system.data_dir, &listed(state)));
    fetch(via, &state.system.data_dir, url, meta, now, blocked, settle).await
}

/// [`refresh`] of each source `text` lists, one after another, for a dredgr that is not running
/// (`dredgr import`): no indexer runs, so every file a source dropped is removed. `offer`: the
/// setting `offerBlocklistedDefinitions`. Each source's outcome, in order.
pub async fn refresh_stopped(
    via: &Transport,
    data_dir: &Path,
    text: &str,
    offer: bool,
    now: i64,
) -> Vec<(String, Result<Done, String>)> {
    let mut out = Vec::new();
    for url in sources(text) {
        let meta = read_meta(data_dir, url);
        let got = fetch(
            via,
            data_dir,
            url,
            meta.as_ref(),
            now,
            (!offer).then(|| blocklist(data_dir, text)),
            Box::new(|folder, holds| settle_dropped(folder, holds, &|_| false)),
        )
        .await;
        out.push((url.to_string(), got));
    }
    out
}

/// The definitions a Jackett archive's are not taken for: Prowlarr/Indexers' blocklist as the
/// folders of the sources `text` lists keep it, else the copy here; less
/// [`TAKEN_DESPITE_BLOCKLIST`].
fn blocklist(data_dir: &Path, text: &str) -> HashSet<String> {
    let kept: Vec<String> = dirs(data_dir, text)
        .iter()
        .filter_map(|d| std::fs::read_to_string(d.join(BLOCKLIST)).ok())
        .flat_map(|t| t.lines().map(str::to_string).collect::<Vec<_>>())
        .filter(|l| !l.is_empty())
        .collect();
    if kept.is_empty() {
        blocked_by(BLOCKLIST_COPY.iter().map(|s| s.to_string()))
    } else {
        blocked_by(kept.into_iter())
    }
}

/// What becomes of the files the source no longer holds: given the folder and the archive's names
/// (none: unchanged), how many were removed and kept.
type Settle = Box<dyn FnOnce(&Path, Option<&HashSet<String>>) -> Result<(usize, usize), String> + Send>;

/// `blocked`: the definitions a Jackett archive's are not taken for; none: all are taken (the
/// setting `offerBlocklistedDefinitions`).
fn fetch<'a>(
    transport: &'a Transport,
    data_dir: &'a Path,
    url: &'a str,
    meta: Option<&'a Meta>,
    now: i64,
    blocked: Option<HashSet<String>>,
    settle: Settle,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Done, String>> + Send + 'a>> {
    Box::pin(fetch_now(transport, data_dir, url, meta, now, blocked, settle))
}

async fn fetch_now(
    transport: &Transport,
    data_dir: &Path,
    url: &str,
    meta: Option<&Meta>,
    now: i64,
    blocked: Option<HashSet<String>>,
    settle: Settle,
) -> Result<Done, String> {
    let folder = dir(data_dir, url);
    let held = meta.filter(|_| folder.is_dir());
    let offer = blocked.is_none();
    let asked = held.filter(|m| current(m, offer));
    let (etag, since) = (asked.and_then(|m| m.etag.clone()), asked.and_then(|m| m.last_modified.clone()));
    let mut at = url.to_string();
    let mut hops = 0;
    let resp = loop {
        let mut headers: Vec<(&str, &str)> = Vec::new();
        headers.extend(etag.as_deref().map(|e| ("If-None-Match", e)));
        headers.extend(since.as_deref().map(|s| ("If-Modified-Since", s)));
        let resp = transport.call("GET", &at, &headers, None, LIMIT).await.map_err(|e| e.to_string())?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) && hops < REDIRECTS {
            let to = resp
                .header("location")
                .and_then(|l| follow(&at, l))
                .ok_or_else(|| format!("answered {} without a usable Location", resp.status))?;
            at = to;
            hops += 1;
            continue;
        }
        break resp;
    };
    let (body, etag, last_modified) = match resp.status {
        304 if etag.is_some() || since.is_some() => (None, etag, since),
        200 => {
            let header = |name: &str| resp.header(name).map(str::to_string);
            let (e, m) = (header("etag"), header("last-modified"));
            (Some(resp.body), e, m)
        }
        s => return Err(format!("answered {s}")),
    };
    let (url, files, note, blocklisted) = (
        url.to_string(),
        held.map_or(0, |m| m.files),
        held.and_then(|m| m.note.clone()),
        held.and_then(|m| m.blocklisted),
    );
    tokio::task::spawn_blocking(move || {
        let staged = body.map(|zip| stage(&folder, &zip, &blocked.unwrap_or_default())).transpose()?;
        let blocklisted = staged.as_ref().map_or(blocklisted, |s| s.jackett.then_some(offer));
        let (removed, kept) = settle(&folder, staged.as_ref().map(|s| &s.names))?;
        let (done, note) = match staged {
            Some(s) => (
                Done::Installed(Installed {
                    files: s.names.len(),
                    written: s.written,
                    removed,
                    kept,
                    skipped: s.skipped,
                    blocked: s.blocked,
                }),
                s.note,
            ),
            None => {
                if removed > 0 {
                    crate::log!(Info, "definitions: {removed} {url} dropped removed (no indexer uses them now)");
                }
                (Done::Unchanged, note)
            }
        };
        let files = if let Done::Installed(i) = done { i.files } else { files };
        crate::alloc::trim();
        write_meta(&folder, &Meta { url, etag, last_modified, checked: now, files, note, blocklisted })
            .map_err(|e| format!("cannot record the download: {e}"))?;
        Ok(done)
    })
    .await
    .map_err(|e| format!("the refresh panicked: {e}"))?
}

/// The names of the files in `folder` the configured indexers run on.
fn used_in(state: &crate::api::State, folder: &Path) -> HashSet<String> {
    let paths: Vec<PathBuf> =
        state.config.with(|c| c.indexers.values().filter_map(|ix| ix.cfg.definition.clone()).collect());
    files_in(&paths, folder)
}

/// The names of the files of `paths` that lie in `folder` (also through another spelling of it).
pub(crate) fn files_in(paths: &[PathBuf], folder: &Path) -> HashSet<String> {
    let canonical = folder.canonicalize().ok();
    paths
        .iter()
        .filter(|p| {
            p.parent().is_some_and(|d| d == folder || (canonical.is_some() && d.canonicalize().ok() == canonical))
        })
        .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
        .collect()
}

/// The URL a redirect from `from` to `location` leads to: absolute, or a path on the same site.
fn follow(from: &str, location: &str) -> Option<String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Some(location.to_string());
    }
    if !location.starts_with('/') || location.starts_with("//") {
        return None;
    }
    let scheme_end = from.find("://")? + 3;
    let host_end = from[scheme_end..].find('/').map_or(from.len(), |i| scheme_end + i);
    Some(format!("{}{location}", &from[..host_end]))
}

/// Whether a file name is a definition's: `<id>.yml`, the id letters, digits, `-`, `_` and `.`,
/// not starting with `.` (the catalogue takes a file's name as its id).
fn is_definition(name: &str) -> bool {
    let Some(id) = name.strip_suffix(".yml") else { return false };
    !id.is_empty()
        && id.len() <= 200
        && !id.starts_with('.')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn write_synced(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut f = std::fs::File::create(path)?;
    f.write_all(data)?;
    f.sync_all()
}

/// The suffix of a file being written; a name the catalogue never reads (not `.yml`).
const NEW: &str = ".new";

/// Mirror the archive `zip` into `dir` (made if missing): changed and new files written, files it
/// no longer holds removed unless `keep` says an indexer uses them (then named in the folder's
/// `.dropped`), unchanged ones left alone. Every file is read and checked before the first rename,
/// so an archive that fails leaves the folder as it was.
pub fn install(dir: &Path, zip: &[u8], keep: &dyn Fn(&str) -> bool) -> Result<Installed, String> {
    install_blocking(dir, zip, &blocked_by(BLOCKLIST_COPY.iter().map(|s| s.to_string())), keep)
}

/// [`install`] with a Jackett archive's definitions taken as when a listed Prowlarr/Indexers
/// source holds `blocklist` (its `scripts/blocklist.txt`), as a refresh takes them.
pub fn install_listed(
    dir: &Path,
    zip: &[u8],
    blocklist: &str,
    keep: &dyn Fn(&str) -> bool,
) -> Result<Installed, String> {
    install_blocking(dir, zip, &blocked_by(blocklist_names(blocklist).into_iter()), keep)
}

fn install_blocking(
    dir: &Path,
    zip: &[u8],
    blocked: &HashSet<String>,
    keep: &dyn Fn(&str) -> bool,
) -> Result<Installed, String> {
    let s = stage(dir, zip, blocked)?;
    let (removed, kept) = settle_dropped(dir, Some(&s.names), keep)?;
    Ok(Installed { files: s.names.len(), written: s.written, removed, kept, skipped: s.skipped, blocked: s.blocked })
}

/// An archive's definitions written into the folder: their names, how many were written (new or
/// changed), the entries that are not definitions taken, those blocked, what the archive holds
/// that is not read, and whether it is Jackett's.
struct Staged {
    names: HashSet<String>,
    written: usize,
    skipped: usize,
    blocked: usize,
    note: Option<String>,
    jackett: bool,
}

/// The definitions an archive holds, by its shape (the module's documentation): each one's file
/// name and entry; the blocked ones' count; the archive's blocklist (Prowlarr/Indexers'); and
/// what it holds that is not read; whether it is Jackett's.
struct Taken<'z> {
    files: Vec<(String, &'z zip::Entry)>,
    jackett: bool,
    blocked: usize,
    blocklist: Option<&'z zip::Entry>,
    versions: Option<&'z zip::Entry>,
    newer: Option<u32>,
}

/// Where Jackett keeps its definitions in its repository.
const JACKETT_DIR: &str = "src/Jackett.Common/Definitions/";

fn take<'z>(entries: &'z [zip::Entry], blocked: &HashSet<String>) -> Result<Taken<'z>, String> {
    let mut t = Taken { files: Vec::new(), jackett: false, blocked: 0, blocklist: None, versions: None, newer: None };
    t.files = entries.iter().filter(|e| is_definition(&e.name)).map(|e| (e.name.clone(), e)).collect();
    if !t.files.is_empty() {
        return Ok(t);
    }
    let under_top = |e: &'z zip::Entry| e.name.split_once('/').map(|(_, rest)| (rest, e));
    let mut by_name: HashMap<&str, (u32, &zip::Entry)> = HashMap::new();
    for (rest, e) in entries.iter().filter_map(under_top) {
        match rest {
            "VERSIONS" => t.versions = Some(e),
            "scripts/blocklist.txt" => t.blocklist = Some(e),
            _ => {}
        }
        let Some((v, name)) = rest.strip_prefix("definitions/v").and_then(|r| r.split_once('/')) else { continue };
        let Ok(v) = v.parse::<u32>() else { continue };
        if v > SCHEMAS[0] {
            t.newer = t.newer.max(Some(v));
        }
        if SCHEMAS.contains(&v) && is_definition(name) && by_name.get(name).is_none_or(|(had, _)| *had < v) {
            by_name.insert(name, (v, e));
        }
    }
    if !by_name.is_empty() {
        t.files = by_name.into_iter().map(|(n, (_, e))| (n.to_string(), e)).collect();
        return Ok(t);
    }
    t.jackett = true;
    for (rest, e) in entries.iter().filter_map(under_top) {
        let Some(name) = rest.strip_prefix(JACKETT_DIR).filter(|n| is_definition(n)) else { continue };
        if blocked.contains(name) {
            t.blocked += 1;
        } else {
            t.files.push((name.to_string(), e));
        }
    }
    if t.files.is_empty() && t.blocked == 0 {
        return Err(format!(
            "the archive holds no definition: no .yml file at its top, in Prowlarr/Indexers' definitions/v{}/ or v{}/, or in Jackett's {JACKETT_DIR}",
            SCHEMAS[0], SCHEMAS[1]
        ));
    }
    Ok(t)
}

/// The schema version `VERSIONS` names as `MAX_VERSION=<n>`, if it does.
fn max_version(text: &str) -> Option<u32> {
    text.lines().find_map(|l| l.trim().strip_prefix("MAX_VERSION=")?.trim().parse().ok())
}

/// The file names a `scripts/blocklist.txt` lists: one a line, `#` comments and blank lines
/// aside.
fn blocklist_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = text.lines().map(str::trim).filter(|l| is_definition(l)).map(str::to_string).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The archive's new and changed files written into `dir` (made if missing); nothing removed.
fn stage(dir: &Path, zip: &[u8], blocked: &HashSet<String>) -> Result<Staged, String> {
    let entries = zip::entries(zip).map_err(|e| e.to_string())?;
    let t = take(&entries, blocked)?;
    if t.files.len() > MAX_FILES {
        return Err(format!("the archive holds {} definitions, more than the {MAX_FILES} taken", t.files.len()));
    }
    let mut names: HashSet<String> = HashSet::with_capacity(t.files.len());
    if let Some((twice, _)) = t.files.iter().find(|(n, _)| !names.insert(n.clone())) {
        return Err(format!("the archive holds {twice} twice"));
    }
    let text = |e: &zip::Entry| {
        zip::read(zip, e, MAX_FILE).map(|d| String::from_utf8_lossy(&d).into_owned()).map_err(|e| e.to_string())
    };
    let newer =
        t.newer.max(t.versions.map(text).transpose()?.as_deref().and_then(max_version).filter(|v| *v > SCHEMAS[0]));
    let note = newer.map(|v| {
        format!(
            "the source holds definitions of schema version {v}; dredgr reads versions {} and {} only",
            SCHEMAS[0], SCHEMAS[1]
        )
    });
    let list = t.blocklist.map(text).transpose()?.map(|t| blocklist_names(&t));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for path in listing(dir)? {
        if path.extension().is_some_and(|x| x == &NEW[1..]) {
            let _ = std::fs::remove_file(&path);
        }
    }
    let mut pending: Vec<(PathBuf, PathBuf)> = Vec::new();
    let staged = (|| {
        let mut total = 0usize;
        let mut put = |name: &str, data: &[u8]| -> Result<(), String> {
            let path = dir.join(name);
            if std::fs::read(&path).is_ok_and(|old| old == data) {
                return Ok(());
            }
            let tmp = dir.join(format!(".{name}{NEW}"));
            write_synced(&tmp, data).map_err(|err| format!("{}: {err}", tmp.display()))?;
            pending.push((tmp, path));
            Ok(())
        };
        for (name, e) in &t.files {
            let data = zip::read(zip, e, MAX_FILE).map_err(|e| e.to_string())?;
            total += data.len();
            if total > MAX_TOTAL {
                return Err(format!("the archive's definitions are more than the {MAX_TOTAL} bytes taken"));
            }
            put(name, &data)?;
        }
        if let Some(list) = &list {
            put(BLOCKLIST, list.iter().map(|n| format!("{n}\n")).collect::<String>().as_bytes())?;
        }
        Ok(())
    })();
    if let Err(why) = staged {
        for (tmp, _) in &pending {
            let _ = std::fs::remove_file(tmp);
        }
        return Err(why);
    }
    let written = pending.iter().filter(|(_, p)| p.extension().is_some_and(|x| x == "yml")).count();
    for (tmp, path) in &pending {
        std::fs::rename(tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(Staged {
        written,
        skipped: entries.len() - names.len() - t.blocked,
        blocked: t.blocked,
        names,
        note,
        jackett: t.jackett,
    })
}

/// The definitions of `dir` its source no longer holds: those not in `holds` (the archive just
/// installed), or, without one, those `.dropped` names. The ones `keep` asks for are named in
/// `.dropped` (written first), the others removed. How many were removed and kept.
fn settle_dropped(
    dir: &Path,
    holds: Option<&HashSet<String>>,
    keep: &dyn Fn(&str) -> bool,
) -> Result<(usize, usize), String> {
    let candidates: Vec<String> = match holds {
        Some(holds) => listing(dir)?
            .iter()
            .filter(|p| p.extension().is_some_and(|x| x == "yml"))
            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
            .filter(|n| !holds.contains(n))
            .collect(),
        None if !dir.is_dir() => return Ok((0, 0)),
        None => crate::catalogue::dropped_in(dir)
            .into_iter()
            .filter(|n| is_definition(n) && dir.join(n).is_file())
            .collect(),
    };
    let (mut kept, gone): (Vec<String>, Vec<String>) = candidates.into_iter().partition(|n| keep(n));
    let list = dir.join(crate::catalogue::DROPPED);
    if kept.is_empty() {
        match std::fs::remove_file(&list) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", list.display())),
            _ => {}
        }
    } else {
        kept.sort_unstable();
        let tmp = dir.join(format!("{}{NEW}", crate::catalogue::DROPPED));
        write_synced(&tmp, (kept.join("\n") + "\n").as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &list).map_err(|e| format!("{}: {e}", list.display()))?;
    }
    for name in &gone {
        let path = dir.join(name);
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    // A rename or removal is durable only once its directory is synced (POSIX).
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok((gone.len(), kept.len()))
}

fn listing(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
}

#[cfg(test)]
pub(crate) mod tests;
