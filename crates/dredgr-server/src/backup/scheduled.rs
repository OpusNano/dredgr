//! Scheduled backups (D-283; FEATURES "Scheduled backups"): every `backupIntervalDays` days a
//! backup, the same archive `GET /backup` sends, is written to `backupFolder` (`backups` in the
//! data directory by default), and those older than `backupRetentionDays` are removed, the newest
//! always kept. Prowlarr's defaults: every 7 days, kept 28.
//!
//! The folder is the record: a backup's time is read from its file name
//! (`dredgr_backup_v<version>_<UTC date>_<UTC time>.zip`, the name `GET /backup` offers), so a
//! start, a restore or a copied folder needs no other state, and nothing else in the folder is
//! ever touched. A backup is due when none in the folder was made in the last interval (one
//! dated in the future does not count: the clock went back). It is written as `<name>.partial`,
//! synced, then renamed, so a file with the name is whole; a `.partial` left by a crash is
//! removed at the next check. `main`'s sweep checks once an hour, the first time at start.

use std::path::{Path, PathBuf};

/// The folder in the data directory when `backupFolder` is empty.
pub const FOLDER: &str = "backups";

/// How often the sweep checks whether a backup is due.
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

const PREFIX: &str = "dredgr_backup_v";
const SUFFIX: &str = ".zip";
const PARTIAL: &str = ".partial";
const DAY_S: i64 = 86_400;

/// When a backup file `name` says it was made (UTC seconds), or None: not a backup's name.
pub fn made_s(name: &str) -> Option<i64> {
    let rest = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    // `<version>_YYYY.MM.DD_HH.MM.SS`
    let (version, stamp) = rest.split_at_checked(rest.len().checked_sub(20)?)?;
    let stamp = stamp.strip_prefix('_')?;
    if version.is_empty() || stamp.len() != 19 {
        return None;
    }
    let b = stamp.as_bytes();
    if [4, 7].iter().any(|&i| b[i] != b'.') || b[10] != b'_' || [13, 16].iter().any(|&i| b[i] != b'.') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<u32> { if b[r.clone()].iter().all(u8::is_ascii_digit) { stamp[r].parse().ok() } else { None } };
    let (y, mo, d, h, mi, s) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let days = dredgr_engine::date::days_from_civil(i64::from(y), mo, d);
    // 31 February and the like.
    if dredgr_engine::date::civil_from_days(days) != (i64::from(y), mo, d) {
        return None;
    }
    Some(days * DAY_S + i64::from(h * 3600 + mi * 60 + s))
}

/// The backups in a folder: (file name, made), oldest first.
pub type Listed = Vec<(String, i64)>;

/// Whether a backup is due at `now_s`: making them is on and none was made within the last
/// `interval_days` (one dated after `now_s` does not count).
pub fn due(backups: &Listed, now_s: i64, interval_days: u32) -> bool {
    interval_days > 0 && !backups.iter().any(|&(_, made)| made <= now_s && now_s - made < i64::from(interval_days) * DAY_S)
}

/// The backups to remove at `now_s`: made more than `retention_days` ago, except the newest.
pub fn expired(backups: &Listed, now_s: i64, retention_days: u32) -> Vec<String> {
    let newest = backups.iter().map(|&(_, made)| made).max();
    backups.iter().filter(|&&(_, made)| Some(made) != newest && now_s - made > i64::from(retention_days) * DAY_S).map(|(n, _)| n.clone()).collect()
}

/// The folder's backups, and the `.partial` files a crash left; an absent folder holds none.
pub fn list(dir: &Path) -> std::io::Result<(Listed, Vec<String>)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e),
    };
    let (mut backups, mut partials) = (Vec::new(), Vec::new());
    for e in entries {
        let e = e?;
        if !e.file_type()?.is_file() {
            continue;
        }
        let Ok(name) = e.file_name().into_string() else { continue };
        if let Some(whole) = name.strip_suffix(PARTIAL) {
            if made_s(whole).is_some() {
                partials.push(name);
            }
        } else if let Some(made) = made_s(&name) {
            backups.push((name, made));
        }
    }
    backups.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    Ok((backups, partials))
}

/// What one check did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// The backup written, if one was due.
    pub written: Option<PathBuf>,
    /// The backups removed as expired.
    pub removed: Vec<String>,
}

/// The schedule's state in this process (V12-f, D-405): what the last run found, for `GET
/// /backups/schedule` and the health check `backupFailing`; not kept across starts (the folder
/// is the record of what was made).
#[derive(Default)]
pub struct Schedule {
    runs: std::sync::Mutex<Runs>,
    /// Held by a check and by a backup made on request from listing the folder to the last
    /// removal: two never write the same `.partial` or remove what the other counts.
    busy: tokio::sync::Mutex<()>,
}

/// What the last run found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Runs {
    /// When the last check or backup made on request ran (UTC seconds).
    pub ran_s: Option<i64>,
    /// Why the last one failed, and when: a scheduled backup (or one made on request) that
    /// could not be made, or expired ones that could not be removed. None once one works.
    pub failed: Option<(i64, String)>,
}

impl Schedule {
    pub fn runs(&self) -> Runs {
        self.runs.lock().expect("backup runs lock").clone()
    }

    fn ran<T>(&self, now_s: i64, result: &Result<T, String>) {
        let mut r = self.runs.lock().expect("backup runs lock");
        r.ran_s = Some(now_s);
        r.failed = result.as_ref().err().map(|e| (now_s, e.clone()));
    }
}

/// A run recorded, and announced (`GET /events`: the backups and the health checks).
fn ran<T>(state: &crate::api::State, result: &Result<T, String>) {
    state.system.backups.ran(state.now_ms().0 / 1000, result);
    state.system.events().changed(&[crate::events::List::Backups, crate::events::List::Health]);
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> String {
    let p = p.to_path_buf();
    move |e: std::io::Error| format!("{}: {e}", p.display())
}

/// The folder in use, the interval and the retention, as the settings stand.
fn settings(state: &crate::api::State) -> (PathBuf, u32, u32) {
    let sys = &state.system;
    let s = sys.settings.lock().expect("settings lock");
    (s.values.backup_dir(&sys.data_dir), s.values.backup_interval_days, s.values.backup_retention_days)
}

/// One check: a backup written to the folder the settings name if one is due, then the expired
/// ones removed. With backups off (interval 0) nothing is written or removed: the backups
/// there are the only ones left. A failure is the caller's to log and stays in [`Schedule`]
/// (the health check) until a check or a backup made on request works; the next check tries
/// again.
pub async fn check(state: &crate::api::State) -> Result<Done, String> {
    let sys = &state.system;
    let _busy = sys.backups.busy.lock().await;
    let result = checked(state).await;
    ran(state, &result);
    result
}

async fn checked(state: &crate::api::State) -> Result<Done, String> {
    let (dir, interval, retention) = settings(state);
    if interval == 0 {
        return Ok(Done::default());
    }
    let (backups, _) = tidy(&dir)?;
    let now_s = state.now_ms().0 / 1000;
    let mut done = Done::default();
    if due(&backups, now_s, interval) {
        done.written = Some(write_one(state, &dir, now_s).await?);
    }
    done.removed = remove_expired(&dir, now_s, retention)?;
    Ok(done)
}

/// A backup made now, on request (`POST /backups`), whether one is due or not and also with
/// the schedule off: written to the folder in use as a scheduled one is, under the name `GET
/// /backup` gives (one made in the same second is replaced). It counts as the schedule's last
/// backup, as Prowlarr's "Backup Now" moves its task's last run (recorded, D-405); then, the
/// schedule on, the expired ones are removed. Its name and the backups removed.
pub async fn make_now(state: &crate::api::State) -> Result<(String, Vec<String>), String> {
    let sys = &state.system;
    let _busy = sys.backups.busy.lock().await;
    let result = async {
        let (dir, interval, retention) = settings(state);
        tidy(&dir)?;
        let now_s = state.now_ms().0 / 1000;
        let path = write_one(state, &dir, now_s).await?;
        let removed = if interval == 0 { Vec::new() } else { remove_expired(&dir, now_s, retention)? };
        Ok((path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), removed))
    }
    .await;
    ran(state, &result);
    result
}

/// A listed backup removed from the folder in use (`DELETE /backups/{name}`): only a name the
/// folder lists, never a path out of it. False: none has the name.
pub async fn remove(state: &crate::api::State, name: &str) -> Result<bool, String> {
    let _busy = state.system.backups.busy.lock().await;
    let (dir, _, _) = settings(state);
    let (backups, _) = list(&dir).map_err(io(&dir))?;
    if !backups.iter().any(|(n, _)| n == name) {
        return Ok(false);
    }
    let p = dir.join(name);
    match std::fs::remove_file(&p) {
        Ok(()) => {
            super::sync_dir(&dir);
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(&p)(e)),
    }
}

/// The folder's backups, the `.partial` files a crash left removed first.
fn tidy(dir: &Path) -> Result<(Listed, Vec<String>), String> {
    let (backups, partials) = list(dir).map_err(io(dir))?;
    for p in &partials {
        let p = dir.join(p);
        std::fs::remove_file(&p).map_err(io(&p))?;
    }
    Ok((backups, partials))
}

/// A backup made at `now_s` written to `dir` (made owner-only if new); its path.
async fn write_one(state: &crate::api::State, dir: &Path, now_s: i64) -> Result<PathBuf, String> {
    let sys = &state.system;
    let Some(store) = sys.store.as_ref().filter(|s| s.running()) else {
        return Err("the store has stopped".into());
    };
    create_private_dir(dir).map_err(io(dir))?;
    let archive = {
        let _edit = sys.edit.lock().await;
        super::make(store, sys.saver.as_ref(), &sys.data_dir, sys.launch.as_ref().and_then(|l| l.config.as_deref()), now_s).await?
    };
    let path = dir.join(&archive.name);
    let at = path.clone();
    tokio::task::spawn_blocking(move || write_file(archive, &at)).await.map_err(|e| format!("the backup panicked: {e}"))??;
    // The backup's buffers (the store's copy, the indexers read, the archive and its
    // encoder: ~1 MB and ~5,000 blocks on the bench's store) were freed on the store's and a
    // blocking thread's heaps, which searches do not reuse: given back now, not at the next
    // quiet spell (the first one at start kept RSS 1 MB higher through the bench, D-319).
    crate::alloc::trim();
    store.trim();
    Ok(path)
}

/// The backups past the retention removed, the newest kept; their names.
fn remove_expired(dir: &Path, now_s: i64, retention: u32) -> Result<Vec<String>, String> {
    let (backups, _) = list(dir).map_err(io(dir))?;
    let mut removed = Vec::new();
    for name in expired(&backups, now_s, retention) {
        let p = dir.join(&name);
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(&p)(e)),
            _ => removed.push(name),
        }
    }
    Ok(removed)
}

/// `archive` written to `path` through `<path>.partial`: synced, then renamed.
fn write_file(archive: super::Archive, path: &Path) -> Result<(), String> {
    use std::io::Write as _;
    let mut partial = path.as_os_str().to_owned();
    partial.push(PARTIAL);
    let partial = PathBuf::from(partial);
    let io = |e: std::io::Error| format!("{}: {e}", partial.display());
    let result = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut file = std::io::BufWriter::new(o.open(&partial).map_err(io)?);
        let mut failed = None;
        archive.write(&mut |b| match file.write_all(&b) {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        })?;
        if let Some(e) = failed {
            return Err(io(e));
        }
        let file = file.into_inner().map_err(|e| io(e.into_error()))?;
        file.sync_all().map_err(io)?;
        std::fs::rename(&partial, path).map_err(|e| format!("{} to {}: {e}", partial.display(), path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    } else if let Some(dir) = path.parent() {
        super::sync_dir(dir);
    }
    result
}

/// The folder and its parents, the folder itself owner-only when made here (a backup holds
/// every secret dredgr holds).
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = DAY_S;

    fn named(made: i64) -> String {
        super::super::Archive::name_at(made)
    }

    /// The names `GET /backup` offers read back to their time; anything else is no backup.
    #[test]
    fn a_backups_time_is_read_from_its_name() {
        for t in [0, 1_763_469_296, 1_763_469_296 + 59, 4_102_444_799, 951_782_400] {
            assert_eq!(made_s(&named(t)), Some(t), "{}", named(t));
        }
        assert_eq!(made_s("dredgr_backup_v0.1.0_2026.11.18_20.45.07.zip"), Some(1_795_034_707));
        assert_eq!(made_s("dredgr_backup_v1.2.3-rc_1_2026.02.28_00.00.00.zip"), Some(1_772_236_800));
        for not in [
            "dredgr_backup_v0.1.0_2026.11.18_20.45.07.zip.partial",
            "dredgr_backup_v_2026.11.18_20.45.07.zip",
            "dredgr_backup_v0.1.0_2026.02.30_20.45.07.zip",
            "dredgr_backup_v0.1.0_2026.13.18_20.45.07.zip",
            "dredgr_backup_v0.1.0_2026.11.18_24.45.07.zip",
            "dredgr_backup_v0.1.0_2026.11.18-20.45.07.zip",
            "dredgr_backup_v0.1.0_2026.11.18_20.45.+7.zip",
            "dredgr_backup_v0.1.0_2026.11.18_20.45.07.ZIP",
            "prowlarr_backup_v2.7.0.5723_2026.11.18_13.48.48.zip",
            "dredgr_backup_v2026.11.18_20.45.07.zip",
            "notes.txt",
            "",
        ] {
            assert_eq!(made_s(not), None, "{not}");
        }
    }

    #[test]
    fn due_once_the_interval_has_passed_since_the_last() {
        let now = 1_763_469_296;
        let at = |ages: &[i64]| -> Listed { ages.iter().map(|&a| (named(now - a), now - a)).collect() };
        assert!(due(&at(&[]), now, 7));
        assert!(!due(&at(&[]), now, 0), "off");
        assert!(!due(&at(&[7 * DAY - 1]), now, 7));
        assert!(due(&at(&[7 * DAY]), now, 7));
        assert!(!due(&at(&[30 * DAY, 0]), now, 7));
        assert!(!due(&at(&[DAY - 60]), now, 1));
        // One from a clock ahead of this one does not hold the next back.
        assert!(due(&at(&[-3 * DAY]), now, 7));
        assert!(!due(&at(&[-3 * DAY, 2 * DAY]), now, 7));
    }

    #[test]
    fn expired_ones_go_but_the_newest_stays() {
        let now = 1_763_469_296;
        let at = |ages: &[i64]| -> Listed { ages.iter().map(|&a| (format!("{a}"), now - a)).collect() };
        assert_eq!(expired(&at(&[40 * DAY, 29 * DAY, 28 * DAY, 3 * DAY]), now, 28), ["3456000", "2505600"]);
        // Only old ones: the newest of them is kept.
        assert_eq!(expired(&at(&[90 * DAY, 60 * DAY]), now, 28), ["7776000"]);
        assert_eq!(expired(&at(&[60 * DAY]), now, 1), Vec::<String>::new());
        assert_eq!(expired(&at(&[]), now, 1), Vec::<String>::new());
    }
}
