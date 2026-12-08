//! Backup and restore (FEATURES: "Backups on a schedule or on request, and restore").
//!
//! A backup is a zip archive, its files deflated ([`crate::deflate`], dredgr's own encoder;
//! stored when that would not make one smaller), of:
//! - `dredgr-backup.json`: what made it (dredgr's version, the time, the data directory);
//! - `dredgr.db`: a consistent copy of the store (`VACUUM INTO`, after the saver's pending
//!   writes): indexers, apps, tags, profiles, proxies, settings, sessions, back-off, history;
//! - `link.key`: the download-link key, so the links the apps hold keep working;
//! - `config.json`: the config file as it is now, for the operator (a restore never writes it:
//!   it is the operator's, may be read-only, and names the data directory);
//! - `definitions/custom/<id>.yml`: the custom definitions;
//! - `definitions/<folder>/<id>.yml`: the downloaded definitions the indexers run on, in their
//!   source's folder (`crate::upstream`; `definitions/upstream` before dredgr 1.4): one the
//!   source has dropped since is in no later download. Restored where no file is there already;
//!   an indexer on one moves to the file the folders offer for its id after the next refresh.
//!
//! It holds every secret dredgr holds; its files unzip owner-only.
//!
//! A restore is staged while dredgr runs: the files are written to `<data directory>/restore/`,
//! the store there is opened (migrated if older, refused if newer or not dredgr's), checked, and
//! read as the next start will read it (the config file's indexers and proxies written to it,
//! the settings resolved, an API key found), so a backup the start would refuse is refused before
//! anything is replaced. Then `restore/ready` is written and dredgr starts again; the start
//! ([`apply_staged`]) moves the staged files in before it opens the store, the replaced ones kept
//! beside as `*.before-restore-<stamp>` (the last restore's only). A start cut short in the middle
//! finishes the moves at the next.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::import::zip;

pub mod scheduled;

/// The archive's files.
pub const MANIFEST: &str = "dredgr-backup.json";
pub const DB: &str = "dredgr.db";
pub const LINK_KEY: &str = "link.key";
pub const CONFIG: &str = "config.json";
const CUSTOM: &str = "definitions/custom/";
/// The downloaded definitions the indexers use: `definitions/<the source's folder>/<file>`.
const DEFINITIONS: &str = "definitions/";

/// The staging folder in the data directory, and the file that says it is complete.
pub const STAGE: &str = "restore";
const READY: &str = "ready";

/// The store's copy while a backup is made, and that copy deflated, in the data directory (each
/// removed once open).
const COPY: &str = "dredgr.db.backup";
const PACKED: &str = "dredgr.db.backup.deflate";

/// The largest backup `POST /restore` takes (it is read whole), and the most its files may unpack
/// to altogether there (deflate packs up to about 1,000 to 1); a larger one restores from the
/// command line (`dredgr restore`).
pub const BODY_LIMIT: usize = 256 << 20;

/// The most a restore takes from a backup's manifest or config file, in bytes.
const SMALL: usize = 16 << 20;

/// The most a backup's files may unpack to altogether in a restore from the command line (which
/// reads the archive whole): the most a zip without ZIP64 says a file holds.
pub const CLI_UNPACKED: usize = u32::MAX as usize;

/// What a backup's database is read in.
const CHUNK: usize = 256 << 10;

/// A zip archive to send: its files in memory, the store's copy (deflated) as an open, unlinked
/// file.
pub struct Archive {
    members: Vec<Member>,
    time: u16,
    date: u16,
    /// The file name to offer (`dredgr_backup_<version>_<UTC time>.zip`).
    pub name: String,
}

struct Member {
    name: String,
    /// 0 stored, 8 deflated.
    method: u16,
    crc: u32,
    /// The file's length, and the length of `data` (as stored in the archive).
    len: u32,
    packed: u32,
    data: Data,
}

enum Data {
    Mem(Vec<u8>),
    File(std::fs::File),
}

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// General purpose flags: names in UTF-8.
const UTF8: u16 = 0x0800;
/// Made by: Unix, zip 2.0 (so the external attributes are a mode).
const MADE_BY: u16 = (3 << 8) | 20;
/// A regular file, owner read and write only.
const MODE: u32 = 0o100_600 << 16;

impl Archive {
    fn new(made_s: i64) -> Archive {
        let (y, mo, d) = dredgr_engine::date::civil_from_days(made_s.div_euclid(86_400));
        let s = made_s.rem_euclid(86_400);
        let (h, mi, sec) = (s / 3600, s / 60 % 60, s % 60);
        let time = ((h << 11) | (mi << 5) | (sec / 2)) as u16;
        let date = if y < 1980 { (1 << 5) | 1 } else { (((y - 1980) << 9) as u16) | ((mo as u16) << 5) | d as u16 };
        Archive { members: Vec::new(), time, date, name: Archive::name_at(made_s) }
    }

    /// The file name of a backup made at `made_s` (UTC seconds):
    /// `dredgr_backup_v<version>_YYYY.MM.DD_HH.MM.SS.zip`, in UTC.
    pub fn name_at(made_s: i64) -> String {
        let (y, mo, d) = dredgr_engine::date::civil_from_days(made_s.div_euclid(86_400));
        let s = made_s.rem_euclid(86_400);
        format!(
            "dredgr_backup_v{}_{y:04}.{mo:02}.{d:02}_{:02}.{:02}.{:02}.zip",
            env!("CARGO_PKG_VERSION"),
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    }

    /// `data`, deflated unless that makes it no smaller.
    fn add(&mut self, name: &str, data: Vec<u8>) -> Result<(), String> {
        let len = u32::try_from(data.len()).map_err(|_| too_large(name))?;
        let crc = crate::decode::crc32(&data);
        let packed = crate::deflate::deflate(&data);
        let (method, data) = if packed.len() < data.len() { (8, packed) } else { (0, data) };
        self.members.push(Member {
            name: name.to_string(),
            method,
            crc,
            len,
            packed: data.len() as u32,
            data: Data::Mem(data),
        });
        Ok(())
    }

    /// `file` from its start, deflated into `spare` (an empty file of the backup's own) as its
    /// CRC-32 is taken; `file` itself stored when that makes it no smaller.
    fn add_file(&mut self, name: &str, mut file: std::fs::File, mut spare: std::fs::File) -> Result<(), String> {
        use std::io::Seek as _;
        let io = |e: std::io::Error| format!("{name}: {e}");
        let mut crc = 0;
        let mut buf = vec![0; CHUNK];
        let mut len: u64 = 0;
        let mut z = crate::deflate::Deflater::new();
        let mut packed: u64 = 0;
        loop {
            let n = file.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            crc = crate::decode::crc32_update(crc, &buf[..n]);
            len += n as u64;
            z.write(&buf[..n]);
            spare.write_all(z.output()).map_err(io)?;
            packed += z.output().len() as u64;
            z.output().clear();
        }
        let rest = z.finish();
        spare.write_all(&rest).map_err(io)?;
        packed += rest.len() as u64;
        let len = u32::try_from(len).map_err(|_| too_large(name))?;
        let (method, packed, mut data) =
            if packed < u64::from(len) { (8, packed as u32, spare) } else { (0, len, file) };
        data.rewind().map_err(io)?;
        self.members.push(Member { name: name.to_string(), method, crc, len, packed, data: Data::File(data) });
        Ok(())
    }

    /// The archive's size in bytes.
    pub fn size(&self) -> u64 {
        self.members.iter().map(|m| 30 + 46 + 2 * m.name.len() as u64 + u64::from(m.packed)).sum::<u64>() + 22
    }

    /// Hand the archive to `out` piece by piece (the database in [`CHUNK`]s); stops early, with
    /// `Ok(false)`, when `out` takes no more (the client went away).
    pub fn write(self, out: &mut dyn FnMut(Bytes) -> bool) -> Result<bool, String> {
        if self.size() > u64::from(u32::MAX) || self.members.len() >= 0xffff {
            return Err("the backup is 4 GiB or more: too large for a zip without ZIP64".into());
        }
        let (time, date, count) = (self.time, self.date, (self.members.len() as u16).to_le_bytes());
        let mut at: u32 = 0;
        let mut central = Vec::new();
        for m in self.members {
            let h = header(&m, time, date, None);
            central.extend_from_slice(&header(&m, time, date, Some(at)));
            at += h.len() as u32 + m.packed;
            if !out(Bytes::from(h)) {
                return Ok(false);
            }
            match m.data {
                Data::Mem(d) => {
                    if !out(Bytes::from(d)) {
                        return Ok(false);
                    }
                }
                Data::File(mut f) => {
                    let mut left = u64::from(m.packed);
                    while left > 0 {
                        let mut buf = vec![0; CHUNK.min(left as usize)];
                        f.read_exact(&mut buf).map_err(|e| format!("{}: {e}", m.name))?;
                        left -= buf.len() as u64;
                        if !out(Bytes::from(buf)) {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        let size = central.len() as u32;
        central.extend_from_slice(&END.to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0, count[0], count[1], count[0], count[1]]);
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&at.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        Ok(out(Bytes::from(central)))
    }
}

/// A file's local header, or with `central` (its local header's offset) its central directory
/// entry.
fn header(m: &Member, time: u16, date: u16, central: Option<u32>) -> Vec<u8> {
    let mut h = Vec::with_capacity(46 + m.name.len());
    match central {
        None => {
            h.extend_from_slice(&LOCAL.to_le_bytes());
            h.extend_from_slice(&20u16.to_le_bytes());
        }
        Some(_) => {
            h.extend_from_slice(&CENTRAL.to_le_bytes());
            h.extend_from_slice(&MADE_BY.to_le_bytes());
            h.extend_from_slice(&20u16.to_le_bytes());
        }
    }
    for v in [UTF8, m.method, time, date] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    for v in [m.crc, m.packed, m.len] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    h.extend_from_slice(&(m.name.len() as u16).to_le_bytes());
    h.extend_from_slice(&0u16.to_le_bytes());
    if let Some(offset) = central {
        h.extend_from_slice(&[0; 6]);
        h.extend_from_slice(&MODE.to_le_bytes());
        h.extend_from_slice(&offset.to_le_bytes());
    }
    h.extend_from_slice(m.name.as_bytes());
    h
}

fn too_large(name: &str) -> String {
    format!("{name} is 4 GiB or more: too large for a zip without ZIP64")
}

/// Whether `name` may be a definition's file in a backup: `<id>.yml`, one plain file name.
fn definition_name(name: &str) -> bool {
    name.len() > 4 && name.ends_with(".yml") && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

fn io_err(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// A backup of the running dredgr: the saver's pending writes stored first, the store copied on
/// its own thread (`VACUUM INTO`: consistent, compact), then the other files read.
pub async fn make(
    store: &crate::store::Store,
    saver: Option<&std::sync::Arc<crate::store::Saver>>,
    data_dir: &Path,
    config_path: Option<&Path>,
    made_s: i64,
) -> Result<Archive, String> {
    if let Some(saver) = saver {
        saver.flush().await;
    }
    let copy = data_dir.join(COPY);
    for p in [&copy, &data_dir.join(PACKED)] {
        match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err(p)(e)),
            _ => {}
        }
    }
    crate::store::owner_only(&copy).map_err(io_err(&copy))?;
    let target = crate::os::sqlite_path(&copy).map_err(io_err(&copy))?;
    let target = target.to_str().ok_or_else(|| format!("{}: the path is not UTF-8", copy.display()))?.to_string();
    let copied = store
        .call(move |c| {
            c.execute("VACUUM INTO ?1", [target])?;
            crate::store::indexers::load(c)
        })
        .await;
    let indexers = match copied {
        Ok(ix) => ix,
        Err(e) => {
            let _ = std::fs::remove_file(&copy);
            return Err(e.to_string());
        }
    };
    let (data_dir, config_path) = (data_dir.to_path_buf(), config_path.map(Path::to_path_buf));
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&copy).map_err(io_err(&copy));
        // Unlinked at once: the open file is all that is left of it, gone when sent.
        let _ = std::fs::remove_file(&copy);
        let packed = data_dir.join(PACKED);
        let spare = crate::store::owner_only(&packed).and_then(|()| std::fs::OpenOptions::new().read(true).write(true).open(&packed)).map_err(io_err(&packed));
        let _ = std::fs::remove_file(&packed);
        let mut a = Archive::new(made_s);
        let manifest = serde_json::json!({ "dredgr": env!("CARGO_PKG_VERSION"), "made": crate::openapi::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(made_s.max(0) as u64)), "dataDir": data_dir.to_string_lossy() });
        a.add(MANIFEST, manifest.to_string().into_bytes())?;
        a.add_file(DB, file?, spare?)?;
        let key = data_dir.join("link.key");
        match std::fs::read(&key) {
            Ok(k) => a.add(LINK_KEY, k)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&key)(e)),
        }
        if let Some(path) = &config_path {
            a.add(CONFIG, std::fs::read(path).map_err(io_err(path))?)?;
        }
        let custom = crate::config::custom_dir(&data_dir);
        let mut names: Vec<String> = match std::fs::read_dir(&custom) {
            Ok(entries) => entries.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_file())).filter_map(|e| e.file_name().into_string().ok()).filter(|n| definition_name(n)).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(io_err(&custom)(e)),
        };
        names.sort_unstable();
        for n in names {
            let p = custom.join(&n);
            a.add(&format!("{CUSTOM}{n}"), std::fs::read(&p).map_err(io_err(&p))?)?;
        }
        let mut used: Vec<PathBuf> = indexers.into_iter().filter_map(|ix| ix.definition).filter(|p| crate::upstream::downloaded(&data_dir, p) && p.file_name().and_then(|n| n.to_str()).is_some_and(definition_name)).collect();
        used.sort_unstable();
        used.dedup();
        for p in used {
            let (Some(folder), Some(n)) = (p.parent().and_then(|f| f.file_name()).and_then(|f| f.to_str()), p.file_name().and_then(|n| n.to_str())) else { continue };
            match std::fs::read(&p) {
                Ok(d) => a.add(&format!("{DEFINITIONS}{folder}/{n}"), d)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(&p)(e)),
            }
        }
        Ok(a)
    })
    .await
    .map_err(|e| format!("the backup panicked: {e}"))?
}

/// Why a backup was not staged.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a dredgr backup, or one this dredgr cannot take (a newer one's store).
    Unreadable(String),
    /// A backup dredgr could not start with as configured now.
    WouldNotStart(String),
    /// Its files unpack to more than the caller allows.
    TooLarge(String),
    /// Reading or writing the data directory failed.
    Io(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Unreadable(why) => write!(f, "not a backup dredgr can restore: {why}"),
            Refused::WouldNotStart(why) => {
                write!(f, "dredgr would not start with this backup as it is configured now: {why}")
            }
            Refused::TooLarge(why) => write!(f, "the backup is too large to restore here: {why}"),
            Refused::Io(why) => write!(f, "restore: {why}"),
        }
    }
}

/// The config file in the backup against the one dredgr reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigFile {
    Same,
    Differs,
    /// The backup holds none (dredgr ran without one, or it was taken out).
    Absent,
    /// The backup holds one, but dredgr runs without a config file: it is not
    /// put in place (a restore never writes the config file).
    NoneInUse,
}

/// What a staged backup holds.
#[derive(Debug, PartialEq, Eq)]
pub struct Staged {
    /// When it was made and by which dredgr, as its manifest says.
    pub made: String,
    pub made_by: String,
    pub indexers: usize,
    pub apps: usize,
    pub tags: usize,
    pub proxies: usize,
    pub link_key: bool,
    pub custom_definitions: usize,
    /// Downloaded definitions its indexers run on that the data directory lacks now.
    pub upstream_definitions: usize,
    pub config_file: ConfigFile,
    /// The URL base and the address the next start uses: the backup's settings under what the
    /// config file, the environment and the flags set.
    pub url_base: String,
    pub listen: std::net::SocketAddr,
}

/// The configuration the next start reads (none in tests that start without one: then only
/// the backup itself is checked).
pub struct Next {
    pub config: crate::config::ServiceConfig,
    /// The config file's bytes, to tell whether the backup's copy is the same; none: dredgr
    /// runs without a config file.
    pub bytes: Option<Vec<u8>>,
}

/// Stage `zip` into `data_dir`'s `restore/` for the next start, after checking that it is a
/// dredgr backup and that the start would take it with `next`'s configuration (see the module's
/// documentation). Anything staged before is replaced; on a refusal nothing is left staged.
///
/// The files restored may unpack to at most `unpacked` bytes altogether (refused as
/// [`Refused::TooLarge`] before anything is written), a definition to at most 4 MiB and the
/// manifest and config file to [`SMALL`] each.
pub async fn stage(
    zip: Bytes,
    data_dir: &Path,
    next: Option<Next>,
    now_s: i64,
    unpacked: usize,
) -> Result<Staged, Refused> {
    let stage = data_dir.join(STAGE);
    let result = stage_in(zip, data_dir, &stage, next, now_s, unpacked).await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    result
}

async fn stage_in(
    zip: Bytes,
    data_dir: &Path,
    stage: &Path,
    next: Option<Next>,
    now_s: i64,
    unpacked: usize,
) -> Result<Staged, Refused> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e: std::io::Error| Refused::Io(format!("{}: {e}", p.display()))
    };
    if let Some(next) = &next
        && next.config.data_dir != data_dir
    {
        return Err(Refused::WouldNotStart(format!(
            "the config file now names the data directory {}, not {} where dredgr runs; restore after the restart that takes it",
            next.config.data_dir.display(),
            data_dir.display()
        )));
    }
    let entries = zip::entries(&zip).map_err(|e| Refused::Unreadable(e.to_string()))?;
    let restored = |name: &str| {
        [MANIFEST, DB, LINK_KEY, CONFIG].contains(&name) || name.starts_with(CUSTOM) || name.starts_with(DEFINITIONS)
    };
    let total = entries.iter().filter(|e| restored(&e.name)).fold(0usize, |t, e| t.saturating_add(e.size));
    if total > unpacked {
        return Err(Refused::TooLarge(format!("its files unpack to {total} bytes, more than the {unpacked} allowed")));
    }
    let read = |name: &str| -> Result<Option<Vec<u8>>, Refused> {
        let limit = match name {
            DB => unpacked,
            LINK_KEY => crate::links::KEY_LEN,
            _ => SMALL,
        };
        match entries.iter().find(|e| e.name == name) {
            Some(e) => zip::read(&zip, e, limit).map(Some).map_err(|e| Refused::Unreadable(e.to_string())),
            None => Ok(None),
        }
    };
    let manifest = read(MANIFEST)?.ok_or_else(|| {
        Refused::Unreadable(format!(
            "it holds no {MANIFEST} (a Prowlarr backup is imported, not restored: POST /import)"
        ))
    })?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest).map_err(|e| Refused::Unreadable(format!("{MANIFEST}: {e}")))?;
    let field = |name: &str| {
        manifest[name]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Refused::Unreadable(format!("{MANIFEST} has no {name}")))
    };
    let (made, made_by, old_dir) = (field("made")?, field("dredgr")?, field("dataDir")?);
    let db = read(DB)?.ok_or_else(|| Refused::Unreadable(format!("it holds no {DB}")))?;
    let key = read(LINK_KEY)?;
    if key.as_ref().is_some_and(|k| k.len() != crate::links::KEY_LEN) {
        return Err(Refused::Unreadable(format!("{LINK_KEY} is not a {}-byte key", crate::links::KEY_LEN)));
    }
    let config = read(CONFIG)?;

    match std::fs::remove_dir_all(stage) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(stage)(e)),
        _ => {}
    }
    let (custom, upstream) = (stage.join("custom"), stage.join("downloaded"));
    for d in [&custom, &upstream] {
        std::fs::create_dir_all(d).map_err(io(d))?;
    }
    let db_path = stage.join(DB);
    write_private(&db_path, &db).map_err(io(&db_path))?;
    drop(db);
    if let Some(k) = &key {
        let p = stage.join(LINK_KEY);
        write_private(&p, k).map_err(io(&p))?;
    }
    let (mut custom_definitions, mut upstream_definitions) = (0, 0);
    let downloaded_now = crate::upstream::root(data_dir);
    for e in &entries {
        let (folder, name) = if let Some(n) = e.name.strip_prefix(CUSTOM) {
            (custom.clone(), n)
        } else if let Some(rest) = e.name.strip_prefix(DEFINITIONS) {
            // `definitions/<folder>/<file>`, the folder a source's (`definitions/upstream`
            // before dredgr 1.4).
            let Some((f, n)) = rest.split_once('/') else { continue };
            if f.is_empty()
                || f.starts_with('.')
                || !f.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            {
                return Err(Refused::Unreadable(format!("{}: not a definitions folder's name", e.name)));
            }
            let downloaded_since = !n.is_empty() && downloaded_now.join(f).join(n).exists();
            if downloaded_since {
                continue;
            }
            (upstream.join(f), n)
        } else {
            continue;
        };
        if !definition_name(name) {
            if name.is_empty() {
                continue; // a folder's own entry
            }
            return Err(Refused::Unreadable(format!("{}: not a definition's file name", e.name)));
        }
        let data = zip::read(&zip, e, crate::upstream::MAX_FILE).map_err(|e| Refused::Unreadable(e.to_string()))?;
        std::fs::create_dir_all(&folder).map_err(io(&folder))?;
        let p = folder.join(name);
        write_private(&p, &data).map_err(io(&p))?;
        if folder == custom {
            custom_definitions += 1;
        } else {
            upstream_definitions += 1;
        }
    }
    drop(zip);

    let store = {
        let p = db_path.clone();
        tokio::task::spawn_blocking(move || crate::store::Store::open_with(&p, crate::store::MIGRATIONS))
            .await
            .map_err(|e| Refused::Io(e.to_string()))?
    };
    let store = store.map_err(|e| match e {
        crate::store::Error::Io(..) => Refused::Io(e.to_string()),
        e => Refused::Unreadable(e.to_string()),
    })?;
    let (old_defs, new_defs) = (definitions_prefix(Path::new(&old_dir)), definitions_prefix(data_dir));
    let (file, file_proxies) = match &next {
        Some(n) => (n.config.indexers.clone(), n.config.proxies.iter().map(|p| p.configured()).collect()),
        None => (Vec::new(), Vec::new()),
    };
    let read = store
        .call(move |c| {
            let check: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            if check != "ok" {
                return Ok(Err(format!("its store is damaged: {check}")));
            }
            if old_defs != new_defs {
                c.execute("UPDATE indexer SET definition = ?2 || substr(definition, length(?1) + 1) WHERE kind = 'definition' AND substr(definition, 1, length(?1)) = ?1", [&old_defs, &new_defs])?;
            }
            crate::store::logins::clear(c)?;
            let start = match crate::store::read_start(c, &file, &file_proxies, now_s)? {
                Ok(s) => s,
                Err(why) => return Ok(Err(why)),
            };
            let count = |table: &str| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0));
            let (apps, tags) = (count("app")?, count("tag")?);
            Ok(Ok((start, apps as usize, tags as usize)))
        })
        .await;
    store.close().await;
    let (start, apps, tags) = match read {
        Ok(Ok(r)) => r,
        Ok(Err(why)) => return Err(Refused::WouldNotStart(why)),
        Err(e) => return Err(Refused::Unreadable(e.to_string())),
    };
    let config_file = match (&config, &next) {
        (None, _) => ConfigFile::Absent,
        (Some(c), Some(n)) if n.bytes.as_ref() == Some(c) => ConfigFile::Same,
        (Some(_), Some(Next { bytes: None, .. })) => ConfigFile::NoneInUse,
        (Some(_), _) => ConfigFile::Differs,
    };
    let given = next.as_ref().map(|n| n.config.settings()).unwrap_or_default();
    let settings = crate::settings::Settings::resolve(&given, &start.settings).map_err(Refused::WouldNotStart)?;
    if let Some(n) = &next {
        crate::settings::api_key(n.config.api_key.as_deref(), start.api_key.clone()).map_err(Refused::WouldNotStart)?;
    }
    let ready = stage.join(READY);
    write_private(&ready, now_s.to_string().as_bytes()).map_err(io(&ready))?;
    sync_dir(stage);
    sync_dir(data_dir);
    Ok(Staged {
        made,
        made_by,
        indexers: start.indexers.len(),
        apps,
        tags,
        proxies: start.proxies.len(),
        link_key: key.is_some(),
        custom_definitions,
        upstream_definitions,
        config_file,
        url_base: settings.values.url_base,
        listen: settings.values.listen,
    })
}

/// `<data dir>/definitions/` as the store's definition paths begin with it.
fn definitions_prefix(data_dir: &Path) -> String {
    let mut s = data_dir.join("definitions").to_string_lossy().into_owned();
    s.push(std::path::MAIN_SEPARATOR);
    s
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// What [`apply_staged`] did.
#[derive(Debug, PartialEq, Eq)]
pub struct Applied {
    /// The suffix the replaced files were kept under (`dredgr.db.before-restore-<stamp>`).
    pub kept_as: String,
}

/// At a start, before the store is opened: a restore staged complete (`restore/ready`) moved
/// in, each replaced file kept beside with `.before-restore-<stamp>` (copies of an earlier
/// restore removed once this one is in); a staging left incomplete (a crash while staging) is
/// removed. Each move is a rename in the data directory and is done once: a start cut short
/// finishes the rest at the next.
pub fn apply_staged(data_dir: &Path) -> Result<Option<Applied>, String> {
    let stage = data_dir.join(STAGE);
    let stamp = match std::fs::read_to_string(stage.join(READY)) {
        Ok(s) => s.trim().to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::remove_dir_all(&stage) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err(&stage)(e)),
                _ => {}
            }
            return Ok(None);
        }
        Err(e) => return Err(io_err(&stage.join(READY))(e)),
    };
    if stamp.is_empty() || !stamp.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{}: not a restore's stamp", stage.join(READY).display()));
    }
    let suffix = format!(".before-restore-{stamp}");
    let aside = |name: &str| data_dir.join(format!("{name}{suffix}"));
    // The store with its journal: the old journal must never meet the restored file. A staged
    // file still there means its move is still to do.
    if stage.join(DB).exists() {
        for s in ["-wal", "-shm", "-journal", ""] {
            let now = data_dir.join(format!("{DB}{s}"));
            if now.exists() {
                // `dredgr.db.before-restore-<stamp>-wal` pairs with its file, as SQLite names it.
                rename(&now, &data_dir.join(format!("{DB}{suffix}{s}")))?;
            }
        }
        for s in ["-wal", "-shm", "-journal", ""] {
            let staged = stage.join(format!("{DB}{s}"));
            if staged.exists() {
                rename(&staged, &data_dir.join(format!("{DB}{s}")))?;
            }
        }
    }
    if stage.join(LINK_KEY).exists() {
        let now = data_dir.join(LINK_KEY);
        if now.exists() {
            rename(&now, &aside(LINK_KEY))?;
        }
        rename(&stage.join(LINK_KEY), &now)?;
    }
    let custom = crate::config::custom_dir(data_dir);
    if stage.join("custom").exists() {
        if custom.exists() {
            rename(&custom, &custom.with_file_name(format!("custom{suffix}")))?;
        }
        let parent = custom.parent().expect("definitions folder");
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        rename(&stage.join("custom"), &custom)?;
    }
    let root = crate::upstream::root(data_dir);
    for folder in std::fs::read_dir(stage.join("downloaded")).into_iter().flatten().filter_map(|e| e.ok()) {
        let to_folder = root.join(folder.file_name());
        for e in std::fs::read_dir(folder.path()).into_iter().flatten().filter_map(|e| e.ok()) {
            std::fs::create_dir_all(&to_folder).map_err(io_err(&to_folder))?;
            crate::upstream::claim(&to_folder).map_err(io_err(&to_folder))?;
            let to = to_folder.join(e.file_name());
            if !to.exists() {
                rename(&e.path(), &to)?;
            }
        }
    }
    std::fs::remove_dir_all(&stage).map_err(io_err(&stage))?;
    sync_dir(data_dir);
    let remove_earlier_copies = |dir: &Path| {
        for e in std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".before-restore-") && !name.contains(&suffix) {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
    };
    remove_earlier_copies(data_dir);
    if let Some(parent) = custom.parent() {
        remove_earlier_copies(parent);
    }
    Ok(Some(Applied { kept_as: suffix }))
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| format!("{} to {}: {e}", from.display(), to.display()))
}

#[cfg(test)]
mod tests;
