//! The log: lines with a level, to stdout and to `logs/dredgr.txt` in the data
//! directory.
//!
//! - Four levels ([`Level`]): `error` (something failed that the user must see: the store, a
//!   start), `warn` (something failed that dredgr goes on from: a search, a grab, a sync, a
//!   definition), `info` (what changed: the start, the API's changes, syncs; the default), and
//!   `debug` (every request served and every query and grab, with times). The level is the
//!   `logLevel` setting (`crate::settings`), changed through the API at once; a line above it
//!   costs one relaxed load.
//! - A line: `2026-11-18T12:34:56.789Z INFO  message` (UTC, milliseconds), the same on stdout
//!   (where a service manager or a container keeps it) and in the file; one `write` each, so
//!   lines from many threads never interleave.
//! - The file grows to [`FILE_LIMIT`]; then it becomes `dredgr.1.txt` (the older ones moving
//!   up to `dredgr.4.txt`; the oldest dropped): at most [`FILES`] files, 5 MiB. Prowlarr keeps
//!   `prowlarr.txt` and numbered older files of 1 MB each the same way.
//! - The folder and the files are the owner's alone, as the store (lines name indexers and
//!   sites; every line is scrubbed of the secrets registered with [`hide`] and of links' keys).
//! - A file that cannot be written is let go after one line on stdout saying why; stdout goes on.
//! - While someone follows the log ([`tail`]: `GET /events?log=`), each line is also
//!   handed to them; with nobody following, that costs one relaxed load.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

pub mod hide;
pub mod read;

crate::openapi::api_enum! {
    /// How much dredgr logs: each level adds to the one before.
    pub enum Level {
        /// Only what failed that the user must act on (the store, a start).
        Error = "error",
        /// Also what failed that dredgr goes on from: a search, a grab, a sync, a definition.
        Warn = "warn",
        /// Also what changed: the start, the changes through the API, the apps' syncs.
        Info = "info",
        /// Also every request served and every query and grab, with times.
        Debug = "debug",
    }
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Error, Level::Warn, Level::Info, Level::Debug];

    /// The level a word names (the setting's text; letter case aside). Prowlarr's `trace` is
    /// its most, as dredgr's `debug`.
    pub fn from_word(word: &str) -> Option<Level> {
        if word.eq_ignore_ascii_case("trace") {
            return Some(Level::Debug);
        }
        Level::ALL.into_iter().find(|l| l.word().eq_ignore_ascii_case(word))
    }

    /// As a line shows it, five wide.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN ",
            Level::Info => "INFO ",
            Level::Debug => "DEBUG",
        }
    }
}

#[allow(clippy::derivable_impls, reason = "`api_enum!` declares the enum and takes no derives")]
impl Default for Level {
    fn default() -> Level {
        Level::Info
    }
}

/// The size a file grows to before it is put aside, in bytes.
pub const FILE_LIMIT: u64 = 1 << 20;

/// The files kept: `dredgr.txt` and `dredgr.1.txt` to `dredgr.4.txt`.
pub const FILES: u32 = 5;

/// The file's name in [`dir`].
pub const FILE_NAME: &str = "dredgr.txt";

static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

static FILE: Mutex<Option<Sink>> = Mutex::new(None);

/// The lines handed to those following the log, and how many follow ([`tail`]).
static TAIL: OnceLock<tokio::sync::broadcast::Sender<Line>> = OnceLock::new();
static FOLLOWING: AtomicUsize = AtomicUsize::new(0);

/// Lines kept for a follower that has not taken them yet; one further behind is told so
/// (`RecvError::Lagged`) and reads the log again.
const TAIL_WAITING: usize = 256;

/// A line as handed to those following the log.
#[derive(Clone, Debug)]
pub struct Line {
    pub at_ms: i64,
    pub level: Level,
    /// The message, its lines separated by `\n` (not indented, as `GET /logs` gives it).
    pub message: Arc<str>,
}

/// Follow the log from now on: every line written while the [`Tail`] lives.
pub fn tail() -> Tail {
    let rx = TAIL.get_or_init(|| tokio::sync::broadcast::channel(TAIL_WAITING).0).subscribe();
    FOLLOWING.fetch_add(1, Ordering::Relaxed);
    Tail { rx }
}

/// The lines written since [`tail`]; following ends when it is dropped.
pub struct Tail {
    rx: tokio::sync::broadcast::Receiver<Line>,
}

impl Tail {
    /// The next line; `Err(n)` when `n` lines were missed (this follower fell behind).
    pub async fn next(&mut self) -> Result<Line, u64> {
        loop {
            match self.rx.recv().await {
                Ok(line) => return Ok(line),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => return Err(n),
                // The sender is a static: never closed. Waited on for ever, as no line comes.
                Err(tokio::sync::broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
            }
        }
    }
}

impl Drop for Tail {
    fn drop(&mut self) {
        FOLLOWING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The folder of the log files in `data_dir`.
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// Whether a line at `level` is written.
#[inline]
pub fn enabled(level: Level) -> bool {
    level as u8 <= LEVEL.load(Ordering::Relaxed) || capturing()
}

#[cfg(test)]
fn capturing() -> bool {
    CAPTURES_LIVE.load(Ordering::Relaxed) > 0
}

#[cfg(not(test))]
#[inline(always)]
fn capturing() -> bool {
    false
}

pub fn level() -> Level {
    Level::ALL[usize::from(LEVEL.load(Ordering::Relaxed))]
}

pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

/// Write a line at `level`, if it is [`enabled`]. Through [`crate::log!`].
#[macro_export]
macro_rules! log {
    ($level:ident, $($arg:tt)+) => {
        if $crate::log::enabled($crate::log::Level::$level) {
            $crate::log::write($crate::log::Level::$level, format_args!($($arg)+));
        }
    };
}

/// The file lines go to; `None` when they go to stdout only (none was opened, or writing it
/// failed).
pub fn file() -> Option<PathBuf> {
    FILE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.dir.join(FILE_NAME))
}

/// From now on, lines go to `dir`'s `dredgr.txt` too (appended to what it holds). The folder is
/// made, the owner's alone.
pub fn to_file(dir: &Path) -> std::io::Result<()> {
    let sink = Sink::open(dir.to_path_buf())?;
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    Ok(())
}

/// Write `message` at `level`: to stdout, and to the file when there is one. Not generic, so a
/// line costs its call site only the arguments.
pub fn write(level: Level, message: std::fmt::Arguments<'_>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let text = std::fmt::format(message);
    let text = hide::scrub(&text).unwrap_or(text);
    let line = line(now.as_millis() as i64, level, format_args!("{text}"));
    // Under the lock, so stdout and the file hold the lines in the same order.
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    stdout(&line);
    #[cfg(test)]
    for sink in CAPTURES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        sink.lock().unwrap_or_else(|e| e.into_inner()).push(line.clone());
    }
    if let Some(sink) = file.as_mut()
        && let Err(e) = sink.write(line.as_bytes())
    {
        stdout(&self::line(
            now.as_millis() as i64,
            Level::Error,
            format_args!("the log file in {}: {e}; lines go to stdout only from now on", sink.dir.display()),
        ));
        *file = None;
    }
    // Under the lock too: followers get the lines in the file's order.
    if FOLLOWING.load(Ordering::Relaxed) > 0
        && let Some(tx) = TAIL.get()
    {
        let mut text = text;
        while text.ends_with('\n') {
            text.pop();
        }
        let _ = tx.send(Line { at_ms: now.as_millis() as i64, level, message: text.into() });
    }
}

#[cfg(test)]
type CaptureSink = Arc<Mutex<Vec<String>>>;

#[cfg(test)]
static CAPTURES: Mutex<Vec<CaptureSink>> = Mutex::new(Vec::new());

#[cfg(test)]
static CAPTURES_LIVE: AtomicUsize = AtomicUsize::new(0);

/// Every line written while it lives, as written, at every level whatever the level setting
/// (other tests' lines included: tests run at once in one process, and any of them may change
/// the setting).
#[cfg(test)]
pub struct Capture(CaptureSink);

#[cfg(test)]
impl Capture {
    pub fn start() -> Capture {
        let sink = Arc::default();
        CAPTURES.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::clone(&sink));
        CAPTURES_LIVE.fetch_add(1, Ordering::Relaxed);
        Capture(sink)
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
impl Drop for Capture {
    fn drop(&mut self) {
        CAPTURES.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| !Arc::ptr_eq(s, &self.0));
        CAPTURES_LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A line to stdout. A closed or full stdout loses it and nothing else (`print!` would panic).
#[cfg(not(test))]
fn stdout(line: &str) {
    let _ = std::io::stdout().lock().write_all(line.as_bytes());
}

/// The test harness keeps what `print!` writes for the test that fails.
#[cfg(test)]
fn stdout(line: &str) {
    print!("{line}");
}

/// A line as written: the time in UTC to the millisecond, the level, the message, a line end.
/// A message's own line ends are kept (a multi-line message reads on), a trailing one dropped;
/// each line after its first begins with [`INDENT`], so no message can write what reads as a
/// line of its own (a site's text quoted in one, say) and `GET /logs` tells them apart.
fn line(at_ms: i64, level: Level, message: std::fmt::Arguments<'_>) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(96);
    push_time(&mut out, at_ms);
    let _ = write!(out, " {} ", level.tag());
    let start = out.len();
    let _ = out.write_fmt(message);
    while out.ends_with('\n') {
        out.pop();
    }
    if out[start..].contains('\n') {
        let indented = out[start..].replace('\n', &format!("\n{INDENT}"));
        out.truncate(start);
        out.push_str(&indented);
    }
    out.push('\n');
    out
}

/// `at_ms` (milliseconds since 1970) as a line begins with it: RFC 3339 in UTC to the
/// millisecond, `2026-11-18T12:34:56.789Z`.
pub fn push_time(out: &mut String, at_ms: i64) {
    use std::fmt::Write as _;
    let (y, mo, d) = dredgr_engine::date::civil_from_days(at_ms.div_euclid(86_400_000));
    let ms = at_ms.rem_euclid(86_400_000);
    let s = ms / 1000;
    let _ = write!(out, "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", s / 3600, s / 60 % 60, s % 60, ms % 1000);
}

/// What begins each line of a message after its first, in the file and on stdout.
pub const INDENT: &str = "  ";

/// The open file and its size.
struct Sink {
    dir: PathBuf,
    file: std::fs::File,
    size: u64,
}

impl Sink {
    fn open(dir: PathBuf) -> std::io::Result<Sink> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
            // A folder made before (by hand, or by another build) is made the owner's too.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        // Windows: the folder and file take the data directory's access list.
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir)?;
        let file = Sink::create(&dir)?;
        let size = file.metadata()?.len();
        Ok(Sink { dir, file, size })
    }

    fn create(dir: &Path) -> std::io::Result<std::fs::File> {
        let mut o = std::fs::OpenOptions::new();
        o.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(dir.join(FILE_NAME))
    }

    fn write(&mut self, line: &[u8]) -> std::io::Result<()> {
        if self.size > 0 && self.size + line.len() as u64 > FILE_LIMIT {
            self.rotate()?;
        }
        self.file.write_all(line)?;
        self.size += line.len() as u64;
        Ok(())
    }

    /// `dredgr.txt` becomes `dredgr.1.txt`, each older one moves up one, the oldest goes; a new
    /// `dredgr.txt` is begun. An older file that cannot move now leaves the rotation to a later
    /// line, up to twice the limit: Windows refuses to rename over a file a log page being read
    /// holds open where its POSIX rename is missing (Wine, FAT, some network shares).
    /// Only the first rename replaces a file, so nothing has moved then; a retry goes on.
    fn rotate(&mut self) -> std::io::Result<()> {
        let numbered = |n: u32| self.dir.join(format!("dredgr.{n}.txt"));
        for n in (1..FILES - 1).rev() {
            match std::fs::rename(numbered(n), numbered(n + 1)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) if self.size < 2 * FILE_LIMIT => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        std::fs::rename(self.dir.join(FILE_NAME), numbered(1))?;
        self.file = Sink::create(&self.dir)?;
        self.size = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-log-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_line_has_the_time_in_utc_the_level_and_the_message() {
        // 2026-11-18 12:34:56.789 UTC.
        let at = 1_795_005_296_789;
        assert_eq!(
            line(at, Level::Info, format_args!("listening on {}", 9696)),
            "2026-11-18T12:34:56.789Z INFO  listening on 9696\n"
        );
        assert_eq!(
            line(at, Level::Warn, format_args!("two\nlines\n\n")),
            "2026-11-18T12:34:56.789Z WARN  two\n  lines\n"
        );
        assert_eq!(
            line(at, Level::Info, format_args!("site said:\n2026-11-18T12:34:56.789Z ERROR forged")),
            "2026-11-18T12:34:56.789Z INFO  site said:\n  2026-11-18T12:34:56.789Z ERROR forged\n",
            "a message cannot write a line of its own"
        );
        assert_eq!(line(0, Level::Debug, format_args!("")), "1970-01-01T00:00:00.000Z DEBUG \n");
        assert_eq!(line(at, Level::Error, format_args!("x")).len(), "2026-11-18T12:34:56.789Z ERROR x\n".len());
    }

    #[test]
    fn levels_by_word_prowlarrs_trace_as_debug() {
        for l in Level::ALL {
            assert_eq!(Level::from_word(l.word()), Some(l));
        }
        assert_eq!(Level::from_word("Info"), Some(Level::Info));
        assert_eq!(Level::from_word("trace"), Some(Level::Debug));
        assert_eq!(Level::from_word("verbose"), None);
        assert!(Level::ALL.windows(2).all(|w| (w[0] as u8) < (w[1] as u8)), "each level adds to the one before");
    }

    #[test]
    fn the_file_is_put_aside_at_its_limit_and_at_most_five_are_kept() {
        let d = dir("rotate");
        let mut sink = Sink::open(d.clone()).expect("open");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(d.join(FILE_NAME)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let mut line = vec![b'a'; 1023];
        line.push(b'\n');
        let files = |d: &Path| {
            let mut names: Vec<String> =
                std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        for i in 0..1024 {
            line[0] = b'0' + (i % 10) as u8;
            sink.write(&line).expect("write");
        }
        assert_eq!(files(&d), ["dredgr.txt"]);
        assert_eq!(sink.size, FILE_LIMIT, "1024 lines of 1 KiB fill a file exactly");
        sink.write(b"next\n").expect("write");
        assert_eq!(files(&d), ["dredgr.1.txt", "dredgr.txt"]);
        assert_eq!(std::fs::read(d.join(FILE_NAME)).unwrap(), b"next\n");
        assert_eq!(std::fs::metadata(d.join("dredgr.1.txt")).unwrap().len(), FILE_LIMIT);
        for n in 0..7u8 {
            let mut big = vec![b'0' + n; FILE_LIMIT as usize - 1];
            big.push(b'\n');
            sink.write(&big).expect("write");
        }
        assert_eq!(
            files(&d),
            ["dredgr.1.txt", "dredgr.2.txt", "dredgr.3.txt", "dredgr.4.txt", "dredgr.txt"],
            "the oldest go, five stay"
        );
        assert_eq!(std::fs::read(d.join(FILE_NAME)).unwrap()[0], b'6');
        assert_eq!(std::fs::read(d.join("dredgr.1.txt")).unwrap()[0], b'5');
        assert_eq!(std::fs::read(d.join("dredgr.4.txt")).unwrap()[0], b'2');
        drop(sink);
        let again = Sink::open(d.clone()).expect("open again");
        assert_eq!(again.size, FILE_LIMIT, "a start appends to the file as it was, its size counted");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_line_longer_than_the_limit_is_written_whole() {
        let d = dir("long");
        let mut sink = Sink::open(d.clone()).expect("open");
        let long = vec![b'x'; FILE_LIMIT as usize + 10];
        sink.write(&long).expect("write");
        sink.write(b"after\n").expect("write");
        assert_eq!(std::fs::metadata(d.join("dredgr.1.txt")).unwrap().len(), FILE_LIMIT + 10);
        assert_eq!(std::fs::read(d.join(FILE_NAME)).unwrap(), b"after\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A log page being read holds the files open (`read::open`); a rotation meanwhile renames
    /// over the oldest. Windows refuses that rename while the handle is open (where its POSIX
    /// rename is missing: Wine, FAT, some network shares): the line still goes to the file, the
    /// rotation is done at a line after the read, and the file stays on.
    #[test]
    fn a_rotation_waits_for_a_page_being_read() {
        let d = dir("held");
        let mut sink = Sink::open(d.clone()).expect("open");
        let mut big = vec![b'x'; FILE_LIMIT as usize - 1];
        big.push(b'\n');
        for n in 0..5u8 {
            big[0] = b'0' + n;
            sink.write(&big).expect("write");
        }
        // Files 4 (oldest) to 0 hold '0' to '4'; the reader holds them all.
        let held: Vec<std::fs::File> = std::iter::once(FILE_NAME.to_string())
            .chain((1..FILES).map(|n| format!("dredgr.{n}.txt")))
            .map(|n| std::fs::File::open(d.join(n)).expect("held"))
            .collect();
        sink.write(b"while read\n").expect("a line while the files are held");
        drop(held);
        sink.write(b"after\n").expect("a line after the read");
        // Rotated at the held line (Linux, Windows' POSIX rename) or at the next (Wine): either
        // way every line kept in order, five files, the oldest gone.
        let first = |n: u32| std::fs::read(d.join(format!("dredgr.{n}.txt"))).expect("older")[0];
        assert_eq!((first(1), first(2), first(3), first(4)), (b'4', b'3', b'2', b'1'));
        let newest =
            [std::fs::read(d.join("dredgr.1.txt")).expect("1"), std::fs::read(d.join(FILE_NAME)).expect("0")].concat();
        assert!(newest.ends_with(b"x\nwhile read\nafter\n"), "every line kept in order");
        assert!(newest.len() <= 2 * FILE_LIMIT as usize + 20);
        let _ = std::fs::remove_dir_all(&d);
    }
}
