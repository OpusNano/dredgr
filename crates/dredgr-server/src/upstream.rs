//! Definition refresh (DF-a1, D-229; product decision P4): the upstream definitions downloaded
//! into the data directory, kept there, and refreshed on a schedule.
//!
//! The source is Prowlarr's: `package.zip` of the `Prowlarr/Indexers` definitions as Prowlarr
//! 2.7 fetches it (schema 12, a flat archive of `<id>.yml` files with the v12 files in place of
//! the v11 ones), every 24 h (Prowlarr's task interval, 1440 min, recorded in its
//! `/api/v1/system/task`), through the global proxy unless it bypasses the host (as Prowlarr's,
//! D-207 (3)), under the certificate validation setting. The setting `definitionsUrl` names
//! another archive of the same shape, or none (empty: no download).
//!
//! The archive is mirrored into `<data directory>/definitions/upstream`, the catalogue's second
//! folder (after `definitions/custom`): a file is written only when its bytes changed (a temporary
//! file, synced, then renamed over it), so an unchanged definition keeps its modification time and
//! nothing that reads it reads it again; a file the archive no longer holds is removed. The whole
//! archive is checked (every file's CRC-32) before the folder changes; a damaged, empty or
//! unreadable one changes nothing. `definitions/upstream.json` records the source, its
//! `Last-Modified` (sent back as `If-Modified-Since`, so an unchanged archive is not downloaded
//! again) and when it was last checked, written after the folder: a refresh cut short by a crash
//! is done again at the next start. Offline, the folder is used as it is and the download is tried
//! again after 5 min, doubling up to the 24 h.
//!
//! A file the archive no longer holds that a configured indexer uses is kept (DF-a2b, D-231):
//! named in the folder's `.dropped` (`catalogue::DROPPED`), it is no longer offered, as
//! Prowlarr's list no longer offers it, while its indexers go on reading it by their path, a
//! restart included; it goes at the first refresh after no indexer uses it. A file a refresh
//! changed (or a user changed: a custom definition) is taken by the indexers that use it at once
//! ([`take_changed`], also on the idle sweep), where Prowlarr's keep the old one until an idle
//! spell or a restart (D-230 (2)). "Refresh now" and the refresh's state are the API's
//! `/definition-refresh`.
//!
//! Nothing here runs on the request path or before the socket listens (DESIGN 3.8).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::import::zip;
use crate::transport::Transport;

/// Prowlarr's source (2.7.0.5723: `https://indexers.prowlarr.com/` `master` `/` 12
/// `/package.zip`, read from its binary, D-229).
pub const DEFAULT_URL: &str = "https://indexers.prowlarr.com/master/12/package.zip";
/// How often the source is asked (Prowlarr's 1440 min).
pub const EVERY_S: i64 = 24 * 3600;
/// The first wait after a failed download; doubled after each further one, up to [`EVERY_S`].
pub const RETRY_S: i64 = 5 * 60;
/// The whole download, connection included.
const LIMIT: Duration = Duration::from_secs(120);
/// Redirects followed (a release asset behind a redirect).
const REDIRECTS: usize = 5;
/// Bounds on what an archive may hold: files, one file's size, all files' size (upstream:
/// 585 files, 3.7 MB, the largest under 64 kB).
const MAX_FILES: usize = 10_000;
const MAX_FILE: usize = 4 << 20;
const MAX_TOTAL: usize = 64 << 20;

/// The folder the downloaded definitions are kept in.
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("definitions").join("upstream")
}

fn meta_path(data_dir: &Path) -> PathBuf {
    data_dir.join("definitions").join("upstream.json")
}

/// What the last complete refresh left: written after the folder. Read and written by hand
/// (a serde derive cost ~4 KB of binary).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// The source the folder holds.
    pub url: String,
    /// The source's `Last-Modified`, sent back as `If-Modified-Since`.
    pub last_modified: Option<String>,
    /// When the source was last asked successfully (Unix seconds).
    pub checked: i64,
    /// How many definitions the folder holds.
    pub files: usize,
}

/// The record in `data_dir`, if there is a readable one.
pub fn read_meta(data_dir: &Path) -> Option<Meta> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(meta_path(data_dir)).ok()?).ok()?;
    let last_modified = match &v["last_modified"] {
        serde_json::Value::Null => None,
        l => Some(l.as_str()?.to_string()),
    };
    Some(Meta { url: v["url"].as_str()?.to_string(), last_modified, checked: v["checked"].as_i64()?, files: usize::try_from(v["files"].as_u64()?).ok()? })
}

fn write_meta(data_dir: &Path, meta: &Meta) -> std::io::Result<()> {
    let path = meta_path(data_dir);
    let tmp = data_dir.join("definitions").join("upstream.json.new");
    let v = serde_json::json!({ "url": meta.url, "last_modified": meta.last_modified, "checked": meta.checked, "files": meta.files });
    write_synced(&tmp, v.to_string().as_bytes())?;
    std::fs::rename(&tmp, &path)
}

/// What a refresh did to the folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    /// Definitions the archive holds.
    pub files: usize,
    /// Of those, written because they were new or changed.
    pub written: usize,
    /// Removed: the archive holds them no more and no indexer uses them.
    pub removed: usize,
    /// Kept: the archive holds them no more, but an indexer uses them (no longer offered).
    pub kept: usize,
    /// Entries that are not a definition at the archive's top (`schema.json`, folders).
    pub skipped: usize,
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
    status: Mutex<Status>,
    /// Held by the refresh under way: the schedule's and the API's "refresh now" one at a time.
    running: tokio::sync::Mutex<()>,
}

/// The refresh's state since the start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The source last asked, and when (Unix seconds).
    pub url: String,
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

    pub fn status(&self) -> Status {
        self.status.lock().expect("refresh status").clone()
    }
}

/// When the source is next asked (Unix seconds), from the record, whether the folder is there and
/// the failures since the last success (only that source's: a new one is asked at once).
pub fn due(meta: Option<&Meta>, url: &str, folder: bool, status: &Status) -> i64 {
    let scheduled = match meta {
        Some(m) if m.url == url && folder => m.checked.saturating_add(EVERY_S),
        _ => i64::MIN,
    };
    match (status.failures, status.last_try) {
        (n, Some(at)) if n > 0 && status.url == url => scheduled.max(at.saturating_add(retry_after(n))),
        _ => scheduled,
    }
}

/// The wait after `n` failed asks in a row: 5 min, doubled each time, at most 24 h.
pub fn retry_after(n: u32) -> i64 {
    RETRY_S.saturating_mul(1i64 << n.saturating_sub(1).min(20)).min(EVERY_S)
}

/// The refresh, for as long as dredgr runs: on the schedule, or when woken.
pub async fn run(state: std::sync::Arc<crate::api::State>) {
    let sys = &state.system;
    loop {
        let url = sys.settings.lock().expect("settings lock").values.definitions_url.clone();
        if url.is_empty() {
            sys.definitions.wake.notified().await;
            continue;
        }
        let wait = next(&state, &url).saturating_sub(state.now());
        if wait > 0 {
            let _ = tokio::time::timeout(Duration::from_secs(wait as u64), sys.definitions.wake.notified()).await;
            continue;
        }
        once(&state, &url, true).await;
    }
}

/// When `url` is next asked (Unix seconds), by the record, the folder and the failures.
pub fn next(state: &crate::api::State, url: &str) -> i64 {
    let sys = &state.system;
    due(read_meta(&sys.data_dir).as_ref(), url, dir(&sys.data_dir).is_dir(), &sys.definitions.status())
}

/// Ask `url` now (`when_due`: only if it is still due once the refresh under way, if any, has
/// ended), record the outcome, and have the indexers whose definition changed take it. Answers
/// the state after.
///
/// Boxed: its two callers (the schedule, the API) share one copy of its code (inlined, each
/// carried its own).
pub fn once<'a>(state: &'a std::sync::Arc<crate::api::State>, url: &'a str, when_due: bool) -> std::pin::Pin<Box<dyn std::future::Future<Output = Status> + Send + 'a>> {
    Box::pin(once_now(state, &state.system.apps, url, when_due))
}

/// [`once`] at once (not only when due), through `via` rather than the apps' transport: an
/// import asks with the certificate validation and global proxy it brings (DF-a2c, D-232).
pub fn once_via<'a>(state: &'a std::sync::Arc<crate::api::State>, via: &'a Transport, url: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Status> + Send + 'a>> {
    Box::pin(once_now(state, via, url, false))
}

async fn once_now(state: &std::sync::Arc<crate::api::State>, via: &Transport, url: &str, when_due: bool) -> Status {
    let sys = &state.system;
    let running = sys.definitions.running.lock().await;
    if when_due && next(state, url) > state.now() {
        return sys.definitions.status();
    }
    let meta = read_meta(&sys.data_dir);
    let folder = dir(&sys.data_dir).is_dir();
    let now = state.now();
    let done = refresh(state, via, url, meta.as_ref(), now).await;
    let after = {
        let mut status = sys.definitions.status.lock().expect("refresh status");
        if status.url != url {
            status.failures = 0;
        }
        url.clone_into(&mut status.url);
        status.last_try = Some(now);
        match &done {
            Ok(done) => {
                if let Done::Installed(i) = done {
                    crate::log!(Info, "definitions: {} from {url} ({} written, {} removed, {} kept for the indexers using them)", i.files, i.written, i.removed, i.kept);
                }
                *status = Status { url: url.to_string(), last_try: Some(now), last_done: Some(*done), failures: 0, error: None };
            }
            Err(why) => {
                status.failures = status.failures.saturating_add(1);
                let kept = meta.as_ref().filter(|_| folder).map_or_else(|| "none downloaded yet".to_string(), |m| format!("the {} downloaded before stay in use", m.files));
                crate::log!(Warn, "definitions: {url}: {why}; {kept}; tried again in {} min", retry_after(status.failures) / 60);
                status.error = Some(why.clone());
            }
        }
        status.clone()
    };
    drop(running);
    if matches!(done, Ok(Done::Installed(i)) if i.written > 0) {
        take_changed(state).await;
    }
    after
}

/// Make anew every indexer whose definition file changed since it was compiled, so it runs the
/// file as it is now (a refresh wrote it, a user edited it); its session, back-off and counted
/// uses carry over, as for a change through the API. Then the apps are synced (the categories
/// may have changed). How many were made anew.
///
/// Boxed: its two callers (a refresh, the idle sweep) share one copy of its code.
pub fn take_changed(state: &std::sync::Arc<crate::api::State>) -> std::pin::Pin<Box<dyn std::future::Future<Output = usize> + Send + '_>> {
    Box::pin(take_changed_now(state))
}

async fn take_changed_now(state: &std::sync::Arc<crate::api::State>) -> usize {
    let definitions: Vec<std::sync::Arc<crate::indexer::Indexer>> = state.config.with(|c| c.indexers.values().filter(|ix| !ix.is_generic()).cloned().collect());
    let changed: Vec<u32> = definitions.iter().filter(|ix| ix.definition_changed()).map(|ix| ix.id).collect();
    drop(definitions);
    if changed.is_empty() {
        return 0;
    }
    let mut renewed = Vec::new();
    {
        let _edit = state.system.edit.lock().await;
        for id in changed {
            // As the last change left it; one made anew meanwhile reads the file as it is.
            let Some(old) = state.indexer(id).filter(|ix| ix.definition_changed()) else { continue };
            let ix = crate::native::indexers::build(state, old.cfg.clone(), Some(&old));
            crate::native::indexers::swap(state, id, Some(std::sync::Arc::clone(&ix)));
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

/// Ask `url` through `via` for the archive (`If-Modified-Since` the one the folder holds, when it
/// holds this source's) and mirror a new one into the folder, keeping the dropped files an indexer
/// uses; then record it.
pub async fn refresh(state: &std::sync::Arc<crate::api::State>, via: &Transport, url: &str, meta: Option<&Meta>, now: i64) -> Result<Done, String> {
    let st = std::sync::Arc::clone(state);
    let settle: Settle = Box::new(move |folder, holds| {
        // Under the edit lock: no indexer is made on a file between the look at what is used and
        // its removal (an API change checks its file is there under the lock).
        let _edit = st.system.edit.blocking_lock();
        let used = used_in(&st, folder);
        settle_dropped(folder, holds, &|name| used.contains(name))
    });
    fetch(via, &state.system.data_dir, url, meta, now, settle).await
}

/// [`refresh`] for a dredgr that is not running (`dredgr import`, DF-a2c): no indexer runs, so
/// every file the source dropped is removed.
pub async fn refresh_stopped(via: &Transport, data_dir: &Path, url: &str, now: i64) -> Result<Done, String> {
    let meta = read_meta(data_dir);
    fetch(via, data_dir, url, meta.as_ref(), now, Box::new(|folder, holds| settle_dropped(folder, holds, &|_| false))).await
}

/// What becomes of the files the source no longer holds: given the folder and the archive's names
/// (none: unchanged), how many were removed and kept.
type Settle = Box<dyn FnOnce(&Path, Option<&std::collections::HashSet<String>>) -> Result<(usize, usize), String> + Send>;

/// Boxed: its two callers (a running dredgr's refresh, `dredgr import`'s) share one copy of its
/// code (inlined, each carried its own: D-232).
fn fetch<'a>(transport: &'a Transport, data_dir: &'a Path, url: &'a str, meta: Option<&'a Meta>, now: i64, settle: Settle) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Done, String>> + Send + 'a>> {
    Box::pin(fetch_now(transport, data_dir, url, meta, now, settle))
}

async fn fetch_now(transport: &Transport, data_dir: &Path, url: &str, meta: Option<&Meta>, now: i64, settle: Settle) -> Result<Done, String> {
    let folder = dir(data_dir);
    let since = meta.filter(|m| m.url == url && folder.is_dir()).and_then(|m| m.last_modified.clone());
    let mut at = url.to_string();
    let mut hops = 0;
    let resp = loop {
        let headers: Vec<(&str, &str)> = since.as_deref().map(|s| ("If-Modified-Since", s)).into_iter().collect();
        let resp = transport.call("GET", &at, &headers, None, LIMIT).await.map_err(|e| e.to_string())?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) && hops < REDIRECTS {
            let to = resp.header("location").and_then(|l| follow(&at, l)).ok_or_else(|| format!("answered {} without a usable Location", resp.status))?;
            at = to;
            hops += 1;
            continue;
        }
        break resp;
    };
    let (body, last_modified) = match resp.status {
        304 if since.is_some() => (None, since),
        200 => {
            let modified = resp.header("last-modified").map(str::to_string);
            (Some(resp.body), modified)
        }
        s => return Err(format!("answered {s}")),
    };
    let (data_dir, url, files) = (data_dir.to_path_buf(), url.to_string(), meta.map_or(0, |m| m.files));
    // One blocking task for the folder and the record (another task type cost ~4 KB of binary).
    tokio::task::spawn_blocking(move || {
        let staged = body.map(|zip| stage(&folder, &zip)).transpose()?;
        let (removed, kept) = settle(&folder, staged.as_ref().map(|s| &s.names))?;
        let done = match staged {
            Some(s) => Done::Installed(Installed { files: s.names.len(), written: s.written, removed, kept, skipped: s.skipped }),
            None => {
                if removed > 0 {
                    crate::log!(Info, "definitions: {removed} the source dropped removed (no indexer uses them now)");
                }
                Done::Unchanged
            }
        };
        let files = if let Done::Installed(i) = done { i.files } else { files };
        // The archive and the files read freed: given back now, not kept at the peak until a
        // quiet spell's trim (measured: RssAnon +1.7 MB after a download without this, D-229).
        crate::alloc::trim();
        write_meta(&data_dir, &Meta { url, last_modified, checked: now, files }).map_err(|e| format!("cannot record the download: {e}"))?;
        Ok(done)
    })
    .await
    .map_err(|e| format!("the refresh panicked: {e}"))?
}

/// The names of the files in `folder` the configured indexers run on.
fn used_in(state: &crate::api::State, folder: &Path) -> std::collections::HashSet<String> {
    let paths: Vec<PathBuf> = state.config.with(|c| c.indexers.values().filter_map(|ix| ix.cfg.definition.clone()).collect());
    files_in(&paths, folder)
}

/// The names of the files of `paths` that lie in `folder` (also through another spelling of it).
pub(crate) fn files_in(paths: &[PathBuf], folder: &Path) -> std::collections::HashSet<String> {
    let canonical = folder.canonicalize().ok();
    paths
        .iter()
        .filter(|p| p.parent().is_some_and(|d| d == folder || (canonical.is_some() && d.canonicalize().ok() == canonical)))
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

/// Whether an archive entry is a definition: `<id>.yml` at the archive's top, the id letters,
/// digits, `-`, `_` and `.`, not starting with `.` (the catalogue takes a file's name as its id).
fn is_definition(name: &str) -> bool {
    let Some(id) = name.strip_suffix(".yml") else { return false };
    !id.is_empty() && id.len() <= 200 && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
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
    let s = stage(dir, zip)?;
    let (removed, kept) = settle_dropped(dir, Some(&s.names), keep)?;
    Ok(Installed { files: s.names.len(), written: s.written, removed, kept, skipped: s.skipped })
}

/// An archive's definitions written into the folder: their names, how many were written (new or
/// changed) and the entries that are not definitions.
struct Staged {
    names: std::collections::HashSet<String>,
    written: usize,
    skipped: usize,
}

/// The archive's new and changed files written into `dir` (made if missing); nothing removed.
fn stage(dir: &Path, zip: &[u8]) -> Result<Staged, String> {
    let entries = zip::entries(zip).map_err(|e| e.to_string())?;
    let (wanted, skipped): (Vec<&zip::Entry>, Vec<&zip::Entry>) = entries.iter().partition(|e| is_definition(&e.name));
    if wanted.is_empty() {
        return Err("the archive holds no definition (no .yml file at its top)".into());
    }
    if wanted.len() > MAX_FILES {
        return Err(format!("the archive holds {} definitions, more than the {MAX_FILES} taken", wanted.len()));
    }
    let mut names: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(wanted.len());
    if let Some(twice) = wanted.iter().find(|e| !names.insert(e.name.clone())) {
        return Err(format!("the archive holds {} twice", twice.name));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Files a refresh cut short left.
    for path in listed(dir)? {
        if path.extension().is_some_and(|x| x == &NEW[1..]) {
            let _ = std::fs::remove_file(&path);
        }
    }
    let mut pending: Vec<(PathBuf, PathBuf)> = Vec::new();
    let staged = (|| {
        let mut total = 0usize;
        for e in &wanted {
            let data = zip::read(zip, e, MAX_FILE).map_err(|e| e.to_string())?;
            total += data.len();
            if total > MAX_TOTAL {
                return Err(format!("the archive's definitions are more than the {MAX_TOTAL} bytes taken"));
            }
            let path = dir.join(&e.name);
            if std::fs::read(&path).is_ok_and(|old| old == data) {
                continue;
            }
            let tmp = dir.join(format!(".{}{NEW}", e.name));
            write_synced(&tmp, &data).map_err(|err| format!("{}: {err}", tmp.display()))?;
            pending.push((tmp, path));
        }
        Ok(())
    })();
    if let Err(why) = staged {
        for (tmp, _) in &pending {
            let _ = std::fs::remove_file(tmp);
        }
        return Err(why);
    }
    for (tmp, path) in &pending {
        std::fs::rename(tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(Staged { names, written: pending.len(), skipped: skipped.len() })
}

/// The definitions of `dir` its source no longer holds: those not in `holds` (the archive just
/// installed), or, without one, those `.dropped` names. The ones `keep` asks for are named in
/// `.dropped` (written first), the others removed. How many were removed and kept.
fn settle_dropped(dir: &Path, holds: Option<&std::collections::HashSet<String>>, keep: &dyn Fn(&str) -> bool) -> Result<(usize, usize), String> {
    let candidates: Vec<String> = match holds {
        Some(holds) => listed(dir)?.iter().filter(|p| p.extension().is_some_and(|x| x == "yml")).filter_map(|p| p.file_name()?.to_str().map(str::to_string)).filter(|n| !holds.contains(n)).collect(),
        None if !dir.is_dir() => return Ok((0, 0)),
        None => crate::catalogue::dropped_in(dir).into_iter().filter(|n| is_definition(n) && dir.join(n).is_file()).collect(),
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
    // The renames and removals themselves made durable.
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok((gone.len(), kept.len()))
}

fn listed(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
}

#[cfg(test)]
pub(crate) mod tests;
