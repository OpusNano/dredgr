//! `GET /backup` and `POST /restore`: what goes in a backup and how a restore is
//! staged and taken is `crate::backup`.
//!
//! A backup holds the edit lock while the store is copied (so two backups never share the copy's
//! file, and a staged restore's lock keeps further backups of a store about to be replaced out),
//! then streams the archive from a blocking task. A restore stages under the edit lock in a task
//! of its own that keeps the lock to the end: no change made through the API after it can be lost
//! with the store it replaces. Once the answer has been sent (hyper drops its body) or the client
//! is gone, `System::restart` rings and `main` starts dredgr again.

use std::sync::Arc;

use bytes::Bytes;
use hyper::StatusCode;
use hyper::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

use super::{Body, Call, Problem};
use crate::backup::{self, ConfigFile, Refused, Staged};
use crate::openapi::{Components, DateTime, Schema, api_enum, api_object};

const PIECES_WAITING: usize = 4;

/// How long a staged restore waits for its answer to be sent before dredgr starts again anyway.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A backup on its way: a zip archive.
pub struct BackupFile {
    name: String,
    size: u64,
    pieces: tokio::sync::mpsc::Receiver<Bytes>,
}

const ZIP: &str = "application/zip";

impl Body for BackupFile {
    fn into_answer(self, status: u16) -> crate::api::Answer {
        let mut r = hyper::Response::new(crate::api::Reply::Pieces(self.pieces));
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        let h = r.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_static(ZIP));
        h.insert(CONTENT_LENGTH, HeaderValue::from(self.size));
        if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", self.name)) {
            h.insert(CONTENT_DISPOSITION, v);
        }
        r
    }
}

impl Schema for BackupFile {
    const CONTENT_TYPE: &'static str = ZIP;

    fn schema(_: &mut Components) -> Value {
        json!({ "type": "string", "contentMediaType": ZIP, "description": "The backup: a zip archive of `dredgr-backup.json` (dredgr's version, the time, the data directory), `dredgr.db` (the store), `link.key` (the download-link key), `config.json` (the config file), `definitions/custom/*.yml` and the downloaded definitions the indexers run on (`definitions/<source folder>/*.yml`). It holds every credential dredgr holds." })
    }
}

pub(super) async fn get_backup(call: Call) -> Result<BackupFile, Problem> {
    let store = super::indexers::store_of(&call)?;
    let sys = &call.state.system;
    let archive = {
        let _edit = sys.edit.lock().await;
        backup::make(
            &store,
            sys.saver.as_ref(),
            &sys.data_dir,
            sys.launch.as_ref().and_then(|l| l.config.as_deref()),
            call.state.now_ms().0 / 1000,
        )
        .await
    };
    let archive = archive.map_err(|e| {
        crate::log!(Error, "backup: {e}");
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("The backup could not be made: {e}."))
    })?;
    let (name, size) = (archive.name.clone(), archive.size());
    let (tx, pieces) = tokio::sync::mpsc::channel(PIECES_WAITING);
    tokio::task::spawn_blocking(move || {
        if let Err(e) = archive.write(&mut |b| tx.blocking_send(b).is_ok()) {
            crate::log!(Error, "backup: {e}");
        }
    });
    Ok(BackupFile { name, size, pieces })
}

api_object! {
    /// A backup dredgr wrote on its schedule, in the folder in use (`backupFolderInUse` in
    /// `GET /settings`).
    pub struct ScheduledBackup {
        /// Its file's name (`dredgr_backup_v<version>_<UTC date>_<UTC time>.zip`): `GET
        /// /backups/{name}` sends it.
        pub name: String,
        /// When it was made, as its name says.
        pub made: DateTime,
        /// Its size in bytes.
        pub size: u64,
    }
}

fn scheduled_dir(state: &crate::api::State) -> std::path::PathBuf {
    let sys = &state.system;
    sys.settings.lock().expect("settings lock").values.backup_dir(&sys.data_dir)
}

/// The backups in `dir` (newest first) and their sizes; one gone since the folder was read is
/// left out.
fn scheduled(dir: &std::path::Path) -> std::io::Result<Vec<ScheduledBackup>> {
    let (listed, _) = backup::scheduled::list(dir)?;
    let mut out = Vec::with_capacity(listed.len());
    for (name, made) in listed.into_iter().rev() {
        let size = match std::fs::metadata(dir.join(&name)) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        out.push(ScheduledBackup {
            name,
            made: DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(made.max(0) as u64)),
            size,
        });
    }
    Ok(out)
}

fn unreadable(dir: &std::path::Path, e: std::io::Error) -> Problem {
    crate::log!(Error, "the scheduled backups: {}: {e}", dir.display());
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("The backups' folder could not be read: {}: {e}.", dir.display()),
    )
}

pub(super) async fn list_backups(call: Call) -> Result<Vec<ScheduledBackup>, Problem> {
    listed(&call.state).await
}

/// The backups in the folder in use, newest first (also Prowlarr's `system/backup`).
pub(crate) async fn listed(state: &crate::api::State) -> Result<Vec<ScheduledBackup>, Problem> {
    let dir = scheduled_dir(state);
    tokio::task::spawn_blocking(move || scheduled(&dir).map_err(|e| unreadable(&dir, e)))
        .await
        .map_err(|e| Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Listing the backups panicked: {e}.")))?
}

fn failed(e: String) -> Problem {
    crate::log!(Error, "backup: {e}");
    Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("The backup failed: {e}."))
}

pub(super) async fn make_backup(call: Call) -> Result<ScheduledBackup, Problem> {
    super::indexers::store_of(&call)?;
    let (name, removed) = backup::scheduled::make_now(&call.state).await.map_err(failed)?;
    crate::log!(Info, "backup made on request: {name}");
    if !removed.is_empty() {
        crate::log!(Info, "scheduled backups past their retention removed: {}", removed.join(", "));
    }
    let made = listed(&call.state).await?.into_iter().find(|b| b.name == name);
    made.ok_or_else(|| {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The backup {name} was written but is gone from the folder."),
        )
    })
}

pub(super) async fn delete_scheduled_backup(call: Call) -> Result<super::NoContent, Problem> {
    let name = call.param("name");
    match delete(&call.state, name).await? {
        true => Ok(super::NoContent),
        false => Err(Problem::new(StatusCode::NOT_FOUND, format!("No scheduled backup is named {name:?}."))),
    }
}

/// A listed backup removed (also Prowlarr's `DELETE system/backup/{id}`): false when the folder
/// lists none of this name.
pub(crate) async fn delete(state: &crate::api::State, name: &str) -> Result<bool, Problem> {
    let removed = backup::scheduled::remove(state, name).await.map_err(|e| {
        crate::log!(Error, "removing the backup {name}: {e}");
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("The backup could not be removed: {e}."))
    })?;
    if removed {
        crate::log!(Info, "backup removed on request: {name}");
    }
    Ok(removed)
}

api_object! {
    /// The schedule of the backups (`backupIntervalDays`, `backupRetentionDays`, `backupFolder`
    /// in `GET /settings`) and how its last run went.
    pub struct BackupSchedule {
        /// A backup every this many days; 0: none are made (those in the folder are kept).
        pub interval_days: u32,
        /// Backups older than this many days are removed, the newest always kept.
        pub retention_days: u32,
        /// The folder in use.
        pub folder: String,
        /// When the newest backup in the folder was made, as its name says; null for none
        /// (or a folder that cannot be read: `failure` says why).
        pub last_backup: Option<DateTime>,
        /// When dredgr last checked whether one was due, or made one on request (it checks
        /// once an hour, first at start); null when it has not since it started.
        pub last_run: Option<DateTime>,
        /// Why the last run failed, null when it worked: a backup that could not be made or
        /// written, expired ones that could not be removed, a folder that cannot be read. The
        /// health check `backupFailing` reports it.
        pub failure: Option<String>,
        /// When the next backup is due: the newest's time plus the interval (the start's
        /// time when the folder holds none); the hourly check makes it within the hour after.
        /// Null with the interval 0.
        pub next_due: Option<DateTime>,
    }
}

fn at_s(s: i64) -> DateTime {
    DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(s.max(0) as u64))
}

pub(super) async fn backup_schedule(call: Call) -> Result<BackupSchedule, Problem> {
    let state = &call.state;
    let dir = scheduled_dir(state);
    let (interval_days, retention_days) = {
        let s = state.system.settings.lock().expect("settings lock");
        (s.values.backup_interval_days, s.values.backup_retention_days)
    };
    let runs = state.system.backups.runs();
    let at = dir.clone();
    let newest = tokio::task::spawn_blocking(move || backup::scheduled::list(&at).map(|(l, _)| l.last().map(|b| b.1)))
        .await
        .map_err(|e| Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Listing the backups panicked: {e}.")))?;
    let (newest, unread) = match newest {
        Ok(n) => (n, None),
        Err(e) => (None, Some(format!("{}: {e}", dir.display()))),
    };
    let started_s = state.system.started.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let next_due =
        (interval_days > 0).then(|| at_s(newest.map_or(started_s, |n| n + i64::from(interval_days) * 86_400)));
    Ok(BackupSchedule {
        interval_days,
        retention_days,
        folder: dir.display().to_string(),
        last_backup: newest.map(at_s),
        last_run: runs.ran_s.map(at_s),
        failure: runs.failed.map(|f| f.1).or(unread),
        next_due,
    })
}

/// Bytes read from a backup's file at a time.
const PIECE: usize = 64 * 1024;

/// The next piece's length with `left` bytes of the file to send. Not `left as usize`: on a
/// 32-bit system that drops a 4 GiB file's high bits.
fn piece_len(left: u64) -> usize {
    usize::try_from(left).map_or(PIECE, |left| left.min(PIECE))
}

pub(super) async fn get_scheduled_backup(call: Call) -> Result<BackupFile, Problem> {
    send_listed(&call.state, call.param("name")).await
}

/// A listed backup's file as written (also Prowlarr's `/backup/scheduled/{name}`).
pub(crate) async fn send_listed(state: &crate::api::State, name: &str) -> Result<BackupFile, Problem> {
    let dir = scheduled_dir(state);
    let name = name.to_string();
    let missing = || Problem::new(StatusCode::NOT_FOUND, format!("No scheduled backup is named {name:?}."));
    let (listed, _) = backup::scheduled::list(&dir).map_err(|e| unreadable(&dir, e))?;
    if !listed.iter().any(|(n, _)| *n == name) {
        return Err(missing());
    }
    let file = match std::fs::File::open(dir.join(&name)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Err(e) => return Err(unreadable(&dir, e)),
    };
    // The open file is sent whole even if the schedule removes it meanwhile.
    let size = file.metadata().map_err(|e| unreadable(&dir, e))?.len();
    let (tx, pieces) = tokio::sync::mpsc::channel(PIECES_WAITING);
    let shown = name.clone();
    tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let (mut file, mut left) = (file, size);
        while left > 0 {
            let mut buf = vec![0; piece_len(left)];
            if let Err(e) = file.read_exact(&mut buf) {
                // The length was sent: the client sees the answer cut short.
                crate::log!(Error, "sending the backup {shown}: {e}");
                return;
            }
            left -= buf.len() as u64;
            if tx.blocking_send(Bytes::from(buf)).is_err() {
                return;
            }
        }
    });
    Ok(BackupFile { name, size, pieces })
}

api_enum! {
    /// The config file in the backup against the one dredgr reads (a restore never writes it).
    pub enum RestoredConfigFile {
        /// The same bytes.
        Same = "same",
        /// Different: the file as it is now stays in use; the backup's copy is in the archive.
        Differs = "differs",
        /// The backup holds none.
        Absent = "absent",
        /// The backup holds one, but dredgr runs without a config file (its settings given by
        /// `DREDGR_*` variables and flags); the backup's copy is in the archive only.
        NoneInUse = "noneInUse",
    }
}

api_object! {
    /// What a staged restore brings; dredgr starts again with it once this answer is sent.
    pub struct RestoreReport {
        /// When the backup was made, as it says.
        pub made: String,
        /// The version of dredgr that made it.
        pub made_by: String,
        /// The restored store's indexers, with the config file's written to it as at every
        /// start (the backup's file indexers the file no longer lists gone).
        pub indexers: u32,
        /// Its apps.
        pub apps: u32,
        /// Its tags.
        pub tags: u32,
        /// Its proxies and FlareSolverrs, the config file's as at every start.
        pub proxies: u32,
        /// Whether the backup brought the download-link key: links the apps hold from before
        /// keep working.
        pub link_key: bool,
        /// Custom definitions restored (those in the data directory now are replaced).
        pub custom_definitions: u32,
        /// Downloaded definitions the backup's indexers run on that the data directory lacked,
        /// put back (one it holds is kept: the newer download).
        pub upstream_definitions: u32,
        pub config_file: RestoredConfigFile,
        /// The URL base dredgr answers under once started again (the backup's, unless the
        /// config file, the environment or a flag sets it); empty for none.
        pub url_base: String,
        /// The address and port it listens on then, by the same rule.
        pub listen: String,
    }
}

/// A restore's answer, which rings `System::restart` once sent.
pub struct Restarting {
    report: RestoreReport,
    sent: tokio::sync::oneshot::Sender<()>,
}

impl Body for Restarting {
    fn into_answer(self, status: u16) -> crate::api::Answer {
        let body = serde_json::to_vec(&self.report).unwrap_or_default();
        let mut r = hyper::Response::new(crate::api::Reply::Signalling(Some(Bytes::from(body)), self.sent));
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        r
    }
}

impl Schema for Restarting {
    fn schema(c: &mut Components) -> Value {
        RestoreReport::schema(c)
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn report(s: Staged) -> RestoreReport {
    let config_file = match s.config_file {
        ConfigFile::Same => RestoredConfigFile::Same,
        ConfigFile::Differs => RestoredConfigFile::Differs,
        ConfigFile::Absent => RestoredConfigFile::Absent,
        ConfigFile::NoneInUse => RestoredConfigFile::NoneInUse,
    };
    RestoreReport {
        made: s.made,
        made_by: s.made_by,
        indexers: count(s.indexers),
        apps: count(s.apps),
        tags: count(s.tags),
        proxies: count(s.proxies),
        link_key: s.link_key,
        custom_definitions: count(s.custom_definitions),
        upstream_definitions: count(s.upstream_definitions),
        config_file,
        url_base: s.url_base,
        listen: s.listen.to_string(),
    }
}

/// The configuration the next start reads, read now: the config file as it is now, the
/// environment and the flags as dredgr started with them (a restart keeps them).
fn next(launch: &crate::config::Launch) -> Result<backup::Next, Refused> {
    let bytes = launch
        .config
        .as_deref()
        .map(|path| std::fs::read(path).map_err(|e| Refused::WouldNotStart(format!("{}: {e}", path.display()))))
        .transpose()?;
    let config = crate::config::ServiceConfig::assemble(launch).map_err(Refused::WouldNotStart)?;
    Ok(backup::Next { config, bytes })
}

pub(super) async fn restore(call: Call) -> Result<Restarting, Problem> {
    super::indexers::store_of(&call)?;
    let (report, sent) = restore_bytes(Arc::clone(&call.state), call.body.clone()).await?;
    Ok(Restarting { report, sent })
}

pub(super) async fn restore_scheduled_backup(call: Call) -> Result<Restarting, Problem> {
    super::indexers::store_of(&call)?;
    let name = call.param("name");
    let Some(body) = read_listed(&call.state, name).await? else {
        return Err(Problem::new(StatusCode::NOT_FOUND, format!("No scheduled backup is named {name:?}.")));
    };
    let (report, sent) = restore_bytes(Arc::clone(&call.state), body).await?;
    Ok(Restarting { report, sent })
}

/// A listed backup's file read whole, as `POST /restore` reads its body (at most its limit);
/// none when the folder lists no backup of this name.
pub(crate) async fn read_listed(state: &crate::api::State, name: &str) -> Result<Option<Bytes>, Problem> {
    let dir = scheduled_dir(state);
    let name = name.to_string();
    tokio::task::spawn_blocking(move || {
        let (listed, _) = backup::scheduled::list(&dir).map_err(|e| unreadable(&dir, e))?;
        if !listed.iter().any(|(n, _)| *n == name) {
            return Ok(None);
        }
        let path = dir.join(&name);
        let size = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(unreadable(&dir, e)),
        };
        if size > backup::BODY_LIMIT as u64 {
            return Err(Problem::new(StatusCode::PAYLOAD_TOO_LARGE, format!("The backup {name} is {size} bytes, more than the {} a restore through the API reads: restore it from the command line.", backup::BODY_LIMIT)));
        }
        match std::fs::read(&path) {
            Ok(b) => Ok(Some(Bytes::from(b))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(unreadable(&dir, e)),
        }
    })
    .await
    .map_err(|e| Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Reading the backup panicked: {e}.")))?
}

/// `body`, a backup, staged; dredgr starts again with it once the answer is sent, which the
/// caller tells through the sender it gets (dropping it starts dredgr again at once). The
/// store must be running (the caller's check).
pub(crate) async fn restore_bytes(
    state: Arc<crate::api::State>,
    body: Bytes,
) -> Result<(RestoreReport, tokio::sync::oneshot::Sender<()>), Problem> {
    let (told, answer) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let sys = &state.system;
        let _edit = sys.edit.lock().await;
        let staged = match sys.launch.as_ref().map(next).transpose() {
            Ok(next) => backup::stage(body, &sys.data_dir, next, state.now_ms().0 / 1000, backup::BODY_LIMIT).await,
            Err(refused) => Err(refused),
        };
        let staged = match staged {
            Ok(s) => s,
            Err(refused) => {
                let _ = told.send(Err(refused));
                return;
            }
        };
        crate::log!(
            Info,
            "restore: the backup made {} by dredgr {} is staged; starting again with it",
            staged.made,
            staged.made_by
        );
        sys.auth.logins.end_all();
        let (sent, gone) = tokio::sync::oneshot::channel();
        let _ = told.send(Ok((staged, sent)));
        let _ = tokio::time::timeout(ANSWER_WAIT, gone).await;
        sys.restart.notify_one();
        // The edit lock is kept until the process is replaced (Windows: its runtime ended).
        std::future::pending::<()>().await;
    });
    match answer.await {
        Ok(Ok((staged, sent))) => Ok((report(staged), sent)),
        Ok(Err(refused)) => {
            let status = match refused {
                Refused::Unreadable(_) => StatusCode::BAD_REQUEST,
                Refused::WouldNotStart(_) => StatusCode::CONFLICT,
                Refused::TooLarge(_) => {
                    return Err(Problem::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!("{refused}. Nothing was changed: restore it from the command line."),
                    ));
                }
                Refused::Io(_) => {
                    crate::log!(Warn, "{refused}");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            };
            Err(Problem::new(status, format!("{refused}. Nothing was changed.")))
        }
        Err(_) => Err(Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The restore stopped; dredgr's log says why. Nothing was changed.",
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_piece_is_never_empty_while_bytes_are_left() {
        use super::{PIECE, piece_len};
        for left in [1u64, 5, PIECE as u64, 1 << 32, (1 << 32) + 5, u64::MAX] {
            assert_eq!(piece_len(left) as u64, left.min(PIECE as u64), "{left} left");
        }
    }
}
