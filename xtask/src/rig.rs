//! Process and path plumbing for the rig: the isolated namespace, the mock, the systems under test.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::http;

pub const MOCK_PORT: u16 = 18100;
/// The mock's HTTPS listener: the same sites over TLS.
pub const MOCK_TLS_PORT: u16 = 18443;
/// The mock's proxy listener: every loopback address is a proxy of its own.
pub const MOCK_PROXY_PORT: u16 = 18200;

/// The rig's throwaway CA (made by the first mock that starts, kept under `.rig/`, never
/// committed): `ca.pem` is what dredgr and Prowlarr trust in the rig (`SSL_CERT_FILE`), in place
/// of the system's store.
pub fn tls_dir() -> PathBuf {
    root().join(".rig/tls")
}

pub fn rig_ca() -> PathBuf {
    tls_dir().join("ca.pem")
}
pub const PROWLARR_PORT: u16 = 9696;

/// The loopback ranges `127.0.<range>.n` of the tasks that need hosts no other task uses (so
/// Prowlarr's per-host spacing never makes one task's request wait for another's), by their
/// third byte; the discriminants keep any two apart. Bytes below 10 belong to `compare` and the
/// tasks that reuse its sites; another task may name a range's address only to point at that
/// range's sites (as `compare imported` does with a backup's indexers).
#[derive(Clone, Copy, Debug)]
pub enum Range {
    Arr = 12,
    ArrBench = 13,
    Sync = 14,
    Backup = 16,
    Redirect = 17,
    GrabFail = 18,
    Api = 19,
    ProxySites = 20,
    Proxies = 21,
    Solvers = 22,
    Flare = 23,
    SyncMore = 24,
    ArrGrabFail = 25,
    SyncBooks = 26,
    PublicBench = 27,
}

impl Range {
    pub fn host(self, n: usize) -> String {
        format!("127.0.{}.{n}", self as u8)
    }

    pub fn contains(self, host: &str) -> bool {
        host.strip_prefix(&format!("127.0.{}.", self as u8)).is_some_and(|n| n.parse::<u8>().is_ok())
    }

    pub fn site_url(self, n: usize, site: &str) -> String {
        format!("http://{}:{MOCK_PORT}/site/{site}/", self.host(n))
    }
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives in the workspace").to_path_buf()
}

/// Where bench and soak results go: `$DREDGR_BENCH_DIR` (relative to the workspace when not
/// absolute), else `bench/` in the workspace, which git ignores.
pub fn bench_dir() -> PathBuf {
    match std::env::var_os("DREDGR_BENCH_DIR").filter(|d| !d.is_empty()) {
        Some(d) => root().join(d),
        None => root().join("bench"),
    }
}

pub fn bench_log() -> PathBuf {
    bench_dir().join("log.jsonl")
}

pub fn run_dir() -> PathBuf {
    root().join(".rig/run")
}

pub fn contained() -> bool {
    std::env::var("DREDGR_CONTAINED").as_deref() == Ok("1")
}

/// Re-run this xtask inside the rig's isolated namespace unless already there. Everything that
/// starts Prowlarr or another system under test must call this first: a Prowlarr with indexers
/// configured sends requests on its own (tests on add, retries), and outside the namespace those
/// could reach real sites.
pub fn ensure_contained() {
    if contained() {
        return;
    }
    let root = root();
    let up = Command::new(root.join("rig/ns.sh")).arg("up").status().expect("run rig/ns.sh");
    if !up.success() {
        eprintln!("xtask: could not bring the rig namespace up");
        std::process::exit(3);
    }
    let exe = std::env::current_exe().expect("own path");
    let status =
        Command::new(root.join("rig/in.sh")).arg(exe).args(std::env::args().skip(1)).status().expect("run rig/in.sh");
    std::process::exit(status.code().unwrap_or(1));
}

/// Measurements that time something (bench, baseline, ab, arr, floor, floor-ab, pgo) hold this
/// lock exclusively for their whole run; the soak, which runs for a day in a namespace of
/// its own, sends nothing new while it is held. Its CPU still counts in `others_cores`.
pub fn quiet_lock_path() -> PathBuf {
    root().join(".rig/quiet.lock")
}

/// Take the measurement lock for the rest of this process (and its children: a re-run inside the
/// namespace finds `DREDGR_QUIET_HELD` and does not wait for its own parent). Waits while another
/// measurement holds it.
pub fn hold_quiet() -> Option<std::fs::File> {
    if std::env::var_os("DREDGR_QUIET_HELD").is_some() {
        return None;
    }
    let path = quiet_lock_path();
    std::fs::create_dir_all(path.parent().expect("lock dir")).expect(".rig dir");
    let file =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).expect("open .rig/quiet.lock");
    if let Err(std::fs::TryLockError::WouldBlock) = file.try_lock() {
        eprintln!("xtask: another measurement holds {}; waiting", path.display());
        file.lock().expect("lock .rig/quiet.lock");
    }
    // SAFETY: called at the start of `main`, before any thread is started.
    unsafe { std::env::set_var("DREDGR_QUIET_HELD", "1") };
    Some(file)
}

pub fn pin(key: &str) -> String {
    let text = std::fs::read_to_string(root().join("rig/pins.env")).expect("rig/pins.env");
    text.lines()
        .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
        .unwrap_or_else(|| panic!("{key} missing from rig/pins.env"))
        .trim()
        .to_string()
}

pub fn git_commit() -> String {
    let out = Command::new("git").args(["rev-parse", "--short", "HEAD"]).current_dir(root()).output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => "uncommitted".to_string(),
    }
}

/// A child process that is killed when the guard is dropped, so a failed run leaves nothing behind.
pub struct Proc {
    child: Child,
}

impl Proc {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn stop(&mut self) {
        // Stopped already (an explicit stop, then the drop's): its pid may be another's by now.
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = Command::new("kill").arg(self.child.id().to_string()).status();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The zone the harness and everything it starts run in unless `TZ` names another: every golden's
/// local dates are in it (`compare::CentralEurope`).
pub const ZONE: &str = "Europe/Amsterdam";

fn spawn(name: &'static str, cmd: &mut Command, log: &Path) -> Proc {
    assert!(contained(), "refusing to start {name} outside the rig namespace");
    let out = std::fs::File::create(log).expect("create log file");
    let err = out.try_clone().expect("clone log handle");
    let core = SUT_CORE.load(std::sync::atomic::Ordering::Relaxed);
    if core != usize::MAX && matches!(name, "dredgr" | "prowlarr") {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: the closure makes one system call (async-signal-safe) and allocates nothing.
        unsafe { cmd.pre_exec(move || set_cores(0, &[core])) };
    }
    if matches!(name, "dredgr" | "prowlarr" | "jackett") {
        // All read OpenSSL's variable: dredgr through rustls-native-certs, .NET on Linux (Prowlarr,
        // Jackett) through OpenSSL itself. Only HTTPS connections read it.
        cmd.env("SSL_CERT_FILE", rig_ca());
    }
    let child =
        cmd.stdin(Stdio::null()).stdout(out).stderr(err).spawn().unwrap_or_else(|e| panic!("cannot start {name}: {e}"));
    Proc { child }
}

fn wait_until(what: &str, timeout: Duration, ready: impl FnMut() -> bool) -> Duration {
    wait_every(what, timeout, Duration::from_millis(5), ready)
}

fn wait_every(what: &str, timeout: Duration, every: Duration, mut ready: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if ready() {
            return start.elapsed();
        }
        std::thread::sleep(every);
    }
    panic!("{what} did not become ready within {timeout:?}");
}

/// How many independent cases a recorder runs at once in one Prowlarr: every
/// case, at most 32 (`RECORD_THREADS` to change it); `SERIAL=1` one at a time.
pub fn record_threads(cases: usize) -> usize {
    if std::env::var_os("SERIAL").is_some_and(|v| v == "1") {
        return 1;
    }
    let most = std::env::var("RECORD_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(32);
    cases.clamp(1, most)
}

pub fn mock_url(path: &str) -> String {
    format!("http://127.0.0.1:{MOCK_PORT}{path}")
}

pub fn start_mock() -> Proc {
    std::fs::create_dir_all(run_dir()).expect("run dir");
    start_mock_with(&root().join("target/release/dredgr-mock"), &run_dir().join("mock.log"))
}

/// Start this mock binary with its output in `log` and wait until it answers.
pub fn start_mock_with(bin: &Path, log: &Path) -> Proc {
    assert!(bin.exists(), "build the mock first: cargo build --release -p dredgr-mock");
    assert!(
        http::get(&mock_url("/__mock/health"), 1).is_err(),
        "a mock already answers on port {MOCK_PORT} in this namespace, likely left by an earlier run: `rig/in.sh pgrep -af dredgr-mock`, then stop it"
    );
    let tls_dir = tls_dir();
    let proc = spawn(
        "dredgr-mock",
        Command::new(bin)
            .args([
                "--listen",
                &format!("0.0.0.0:{MOCK_PORT}"),
                "--tls-listen",
                &format!("0.0.0.0:{MOCK_TLS_PORT}"),
                "--proxy-listen",
                &format!("0.0.0.0:{MOCK_PROXY_PORT}"),
                "--tls-dir",
            ])
            .arg(&tls_dir),
        log,
    );
    wait_until("dredgr-mock", Duration::from_secs(10), || {
        http::get(&mock_url("/__mock/health"), 1).is_ok_and(|r| r.status == 200)
    });
    MOCK_PID.store(proc.pid(), std::sync::atomic::Ordering::Relaxed);
    proc
}

/// The running mock's process id (0 before `start_mock`), for CPU accounting.
pub static MOCK_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn mock_pid() -> u32 {
    MOCK_PID.load(std::sync::atomic::Ordering::Relaxed)
}

pub struct Sut {
    pub name: &'static str,
    pub version: String,
    pub proc: Proc,
    /// Empty for a dredgr whose configuration has no `api_key`: it uses the store's (an imported
    /// Prowlarr key), which the caller knows.
    pub key: String,
    /// `http://host:port` of its feed routes.
    pub base: String,
    /// Time from process start to the first successful answer on `/ping`.
    pub ready_after: Duration,
}

impl From<Prowlarr> for Sut {
    fn from(p: Prowlarr) -> Sut {
        Sut {
            name: "prowlarr",
            version: p.version,
            proc: p.proc,
            key: p.key,
            base: prowlarr_url(""),
            ready_after: p.ready_after,
        }
    }
}

pub const DREDGR_PORT: u16 = 9697;

/// The dredgr build the bench runs by default: `DREDGR_BIN` (the instrumented build of `cargo
/// xtask pgo`, or a saved one), else target/release/dredgr.
pub fn dredgr_bin() -> PathBuf {
    std::env::var_os("DREDGR_BIN").map_or_else(|| root().join("target/release/dredgr"), PathBuf::from)
}

/// Start this dredgr binary with this configuration, its output in `log` under the run directory,
/// and wait for `/ping` on the configuration's `listen` address.
pub fn start_dredgr_at(bin: &Path, config: &Path, log: &str) -> Sut {
    start_dredgr_logged(bin, config, &run_dir().join(log))
}

/// [`start_dredgr_at`] with its output in a file anywhere (the soak keeps its own).
pub fn start_dredgr_logged(bin: &Path, config: &Path, log: &Path) -> Sut {
    assert!(bin.exists(), "no dredgr binary at {}: cargo build --release -p dredgr-server", bin.display());
    let started = Instant::now();
    let proc = spawn("dredgr", Command::new(bin).arg("--config").arg(config), log);
    let text = std::fs::read_to_string(config).expect("dredgr config");
    let cfg = serde_json::from_str::<serde_json::Value>(&text).expect("config json");
    let key = cfg["api_key"].as_str().unwrap_or_default().to_string();
    let base = format!("http://{}", cfg["listen"].as_str().expect("listen"));
    let poll_finer_than_its_start = Duration::from_micros(250);
    wait_every("dredgr", Duration::from_secs(30), poll_finer_than_its_start, || {
        http::get(&format!("{base}/ping"), 1).is_ok_and(|r| r.status == 200)
    });
    let ready_after = started.elapsed();
    Sut {
        name: "dredgr",
        version: format!("{} ({})", env!("CARGO_PKG_VERSION"), git_commit()),
        proc,
        key,
        base,
        ready_after,
    }
}

pub struct Prowlarr {
    pub proc: Proc,
    pub key: String,
    pub version: String,
    /// Time from process start to the first successful answer on `/ping`.
    pub ready_after: Duration,
}

pub fn prowlarr_data_dir() -> PathBuf {
    run_dir().join("prowlarr")
}

pub fn prowlarr_url(path: &str) -> String {
    format!("http://127.0.0.1:{PROWLARR_PORT}{path}")
}

pub fn start_prowlarr() -> Prowlarr {
    start_prowlarr_at(&prowlarr_data_dir())
}

/// Start the pinned Prowlarr on the given data directory and wait until it answers.
pub fn start_prowlarr_at(data: &Path) -> Prowlarr {
    start_prowlarr_clocked(data, None)
}

/// Start Prowlarr on a fresh data directory for cases run at once: started, stopped, its
/// download-link key (`downloadprotectionkey`, else made and saved by the first feed with
/// releases) written, started again. Without it, first feeds at once race to insert the key and
/// all but one answer 500 "UNIQUE constraint failed: Config.Key".
pub fn start_prowlarr_for_cases(data: &Path) -> Prowlarr {
    start_prowlarr_for_cases_clocked(data, None)
}

/// [`start_prowlarr_for_cases`] on the stepped `clock` when one is given.
pub fn start_prowlarr_for_cases_clocked(data: &Path, clock: Option<&Clock>) -> Prowlarr {
    let mut first = start_prowlarr_clocked(data, clock);
    first.proc.stop();
    write_download_key(data);
    start_prowlarr_clocked(data, clock)
}

/// Prowlarr's download-link key (`downloadprotectionkey`) written into its stopped database,
/// so that first searches at once do not race to save it.
pub fn write_download_key(data: &Path) {
    let seed = format!("{:?}{}", Instant::now(), std::process::id());
    let key: String = dredgr_engine::sha1::sha1(seed.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect();
    let sql = format!("INSERT OR IGNORE INTO Config (Key, Value) VALUES ('downloadprotectionkey', '{key}');");
    let out = Command::new("sqlite3").arg(data.join("prowlarr.db")).arg(&sql).output().expect("sqlite3");
    assert!(out.status.success(), "writing Prowlarr's download key: {}", String::from_utf8_lossy(&out.stderr));
}

/// libfaketime as Ubuntu installs it (`apt install faketime`, 0.9.10): it replaces the C
/// library's wall-clock calls (`clock_gettime(CLOCK_REALTIME)`, `gettimeofday`, `time`) in the
/// process it is preloaded into. .NET reads the wall clock through them (Kestrel's
/// `Date` header and the back-off times moved with the file).
pub const FAKETIME_LIB: &str = "/usr/lib/x86_64-linux-gnu/faketime/libfaketime.so.1";

/// How long libfaketime may serve the offset it read before (`FAKETIME_CACHE_DURATION=1`: it
/// reads the file again once its whole-second real clock is more than a second past the last
/// read, so up to 2 s), plus a margin.
const CLOCK_CACHE: Duration = Duration::from_millis(2200);

/// A stepped wall clock for Prowlarr and the apps in the rig, never for dredgr or
/// the mock: the process sees real time plus an offset kept in a file (`+N`, seconds), which only
/// grows. Timers, HTTP timeouts and Kestrel's own clocks stay real (`DONT_FAKE_MONOTONIC=1`), so
/// a wait measured on the monotonic clock still takes real time. One clock per data directory,
/// a fresh one per recording: the clock never steps back.
pub struct Clock {
    file: PathBuf,
    offset: std::cell::Cell<i64>,
}

impl Clock {
    pub fn new(data: &Path) -> Clock {
        let mut name = data.as_os_str().to_owned();
        name.push(".clock");
        let clock = Clock { file: PathBuf::from(name), offset: std::cell::Cell::new(0) };
        clock.write(0);
        clock
    }

    fn write(&self, offset: i64) {
        std::fs::write(&self.file, format!("+{offset}\n")).expect("write the clock file");
        self.offset.set(offset);
    }

    pub fn apply(&self, cmd: &mut Command) {
        assert!(Path::new(FAKETIME_LIB).exists(), "{FAKETIME_LIB} is missing: apt install faketime");
        cmd.env("LD_PRELOAD", FAKETIME_LIB)
            .env("FAKETIME_TIMESTAMP_FILE", &self.file)
            .env("FAKETIME_CACHE_DURATION", "1")
            .env("DONT_FAKE_MONOTONIC", "1");
    }

    /// Seconds the clock is ahead of real time.
    pub fn offset(&self) -> i64 {
        self.offset.get()
    }

    /// Unix seconds as the clocked process reads them.
    pub fn now(&self) -> i64 {
        unix_now() + self.offset()
    }

    /// Move the clock forward so that the process reads at least `t` (unix seconds) once this
    /// returns; nothing when it already does. Waits out libfaketime's cache.
    pub fn advance_to(&self, t: i64) {
        let offset_read_by = unix_now() + CLOCK_CACHE.as_secs() as i64 + 1;
        let offset = t - offset_read_by;
        let real_time_gets_there = offset <= self.offset();
        if real_time_gets_there {
            let wait = t - self.now();
            if wait > 0 {
                std::thread::sleep(Duration::from_secs(wait as u64));
            }
            return;
        }
        assert!(
            offset < MAX_CLOCK_AHEAD.as_secs() as i64,
            "the clock would run {offset} s ahead of real time, over MAX_CLOCK_AHEAD"
        );
        self.write(offset);
        std::thread::sleep(CLOCK_CACHE);
        let wait = t - self.now();
        if wait > 0 {
            std::thread::sleep(Duration::from_secs(wait as u64));
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Prowlarr reads its build time from `Prowlarr.Core.dll`'s modification time. Its update health
/// check asks `prowlarr.servarr.com` for a newer version once that time is over 14 days behind its
/// clock, and in the rig, with no network, that request throws and `CheckHealth` drops every
/// check's result. A build modified now stays clear of that while the clock is less than
/// [`MAX_CLOCK_AHEAD`] ahead.
fn renew_build_time(dll: &Path) {
    let file = std::fs::File::options().write(true).open(dll).expect("open Prowlarr.Core.dll");
    file.set_modified(std::time::SystemTime::now()).expect("set Prowlarr.Core.dll's modification time");
}

/// How far a [`Clock`] may run ahead of real time: under the 14 days after which Prowlarr's update
/// check needs the network (see `renew_build_time`).
pub const MAX_CLOCK_AHEAD: Duration = Duration::from_secs(13 * 24 * 3600);

pub fn start_prowlarr_clocked(data: &Path, clock: Option<&Clock>) -> Prowlarr {
    let version = pin("PROWLARR_VERSION");
    let bin = root().join(format!("vendor/prowlarr/{version}/Prowlarr/Prowlarr"));
    assert!(bin.exists(), "Prowlarr {version} is not fetched: run rig/fetch.sh");
    renew_build_time(&root().join(format!("vendor/prowlarr/{version}/Prowlarr/Prowlarr.Core.dll")));
    let data = data.to_path_buf();
    std::fs::create_dir_all(&data).expect("prowlarr data dir");
    let started = Instant::now();
    let mut cmd = Command::new(bin);
    cmd.arg("-nobrowser").arg(format!("-data={}", data.display()));
    if let Some(clock) = clock {
        clock.apply(&mut cmd);
    }
    let proc = spawn("prowlarr", &mut cmd, &run_dir().join("prowlarr.log"));
    // Under the URL base a kept config.xml sets (Prowlarr answers `/ping` only there).
    let url_base = std::fs::read_to_string(data.join("config.xml"))
        .ok()
        .and_then(|c| {
            c.split_once("<UrlBase>").and_then(|(_, r)| r.split_once("</UrlBase>")).map(|(b, _)| b.to_string())
        })
        .unwrap_or_default();
    let ping = prowlarr_url(&format!("{url_base}/ping"));
    wait_until("Prowlarr", Duration::from_secs(120), || http::get(&ping, 1).is_ok_and(|r| r.status == 200));
    let ready_after = started.elapsed();
    let config = std::fs::read_to_string(data.join("config.xml")).expect("Prowlarr config.xml");
    let key = config
        .split_once("<ApiKey>")
        .and_then(|(_, rest)| rest.split_once("</ApiKey>"))
        .map(|(k, _)| k.to_string())
        .expect("ApiKey in config.xml");
    Prowlarr { proc, key, version, ready_after }
}

pub struct Jackett {
    pub proc: Proc,
    pub port: u16,
    pub key: String,
    /// The admin API's session cookie (`Jackett=...`): Jackett without an admin password hands
    /// it to whoever asks.
    pub cookie: String,
    /// Time from process start to the first login.
    pub ready_after: Duration,
}

/// Whether Jackett answers a search it has answered before from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultCache {
    /// As Jackett ships: on, for 2,100 s.
    Shipped,
    Off,
}

impl Jackett {
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn admin(&self, method: &str, path: &str, body: Option<&str>) -> http::Reply {
        let mut headers = vec![("cookie", self.cookie.as_str())];
        if body.is_some() {
            headers.push(("content-type", "application/json"));
        }
        http::request(method, &self.url(path), &headers, body, 120)
            .unwrap_or_else(|e| panic!("Jackett {method} {path}: {e}"))
    }
}

/// Start the pinned Jackett at `port` on a fresh data directory `data` (its config under
/// `XDG_CONFIG_HOME`): updates off, its result cache as `cache` says, local only; then wait until
/// it answers and log in to its admin API. Its own outside traffic fails inside the namespace.
/// With `proxy` (`127.0.<range>.n`, one of [`Range::Proxies`]) every request it makes goes through
/// that proxy of the mock's, which serves the names the mock's sites are at. Each of `definitions`
/// (a file name, `<id>.yml`, and its text) is loaded instead of Jackett's own of that id.
pub fn start_jackett(
    data: &Path,
    port: u16,
    proxy: Option<&str>,
    cache: ResultCache,
    definitions: &[(String, String)],
) -> Jackett {
    let version = pin("JACKETT_VERSION");
    let bin = root().join(format!("vendor/jackett/{version}/Jackett/jackett"));
    assert!(bin.exists(), "Jackett {version} is not fetched: run rig/fetch.sh jackett");
    let _ = std::fs::remove_dir_all(data);
    let conf = data.join("Jackett");
    std::fs::create_dir_all(&conf).expect("Jackett data dir");
    let seed = format!("{:?}{}{port}", Instant::now(), std::process::id());
    let key: String = dredgr_engine::sha1::sha1(seed.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect();
    let mut config = serde_json::json!({"Port": port, "LocalBindAddress": "127.0.0.1", "AllowExternal": false, "APIKey": key, "AdminPassword": null, "UpdateDisabled": true});
    if cache == ResultCache::Off {
        config["CacheEnabled"] = serde_json::json!(false);
    }
    if let Some(host) = proxy {
        assert!(Range::Proxies.contains(host), "{host} is not one of the mock's proxies");
        // Jackett's `ProxyType`: 0 is HTTP (-1 none, 1 SOCKS4, 2 SOCKS5).
        config["ProxyType"] = serde_json::json!(0);
        config["ProxyUrl"] = serde_json::json!(host);
        config["ProxyPort"] = serde_json::json!(MOCK_PROXY_PORT);
    }
    std::fs::write(conf.join("ServerConfig.json"), config.to_string()).expect("Jackett's config");
    if !definitions.is_empty() {
        let dir = data.join("cardigann/definitions");
        std::fs::create_dir_all(&dir).expect("Jackett's definitions dir");
        for (name, text) in definitions {
            std::fs::write(dir.join(name), text).expect("write definition");
        }
    }
    let mut cmd = Command::new(bin);
    cmd.env("XDG_CONFIG_HOME", data).args([
        "--NoUpdates",
        "--NoRestart",
        "--ListenPrivate",
        "--Port",
        &port.to_string(),
    ]);
    let started = Instant::now();
    let proc = spawn("jackett", &mut cmd, &data.join("jackett.log"));
    // The login page sets the session cookie once the browser shows it keeps cookies.
    let login = format!("http://127.0.0.1:{port}/UI/Login?cookiesChecked=1");
    let mut cookie = String::new();
    wait_until("Jackett", Duration::from_secs(120), || {
        let Ok(r) = http::request("GET", &login, &[("cookie", "TestCookie=1")], None, 2) else { return false };
        cookie = r
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .filter_map(|(_, v)| v.split(';').next())
            .find(|c| c.starts_with("Jackett="))
            .unwrap_or("")
            .to_string();
        !cookie.is_empty()
    });
    Jackett { proc, port, key, cookie, ready_after: started.elapsed() }
}

pub fn memory_kb(pid: u32) -> (u64, u64) {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (field("VmRSS:"), field("VmHWM:"))
}

/// Starts a process's peak resident memory (`memory_kb`) again from what it holds now.
pub fn forget_peak_memory(pid: u32) {
    let path = format!("/proc/{pid}/clear_refs");
    std::fs::write(&path, "5").unwrap_or_else(|e| panic!("{path}: {e}"));
}

pub fn cpu_ms(pid: u32) -> u64 {
    let (user, sys) = cpu_split_ms(pid);
    user + sys
}

/// Cumulative CPU time of a process in microseconds, exact: the kernel's per-process CPU clock
/// (`clock_getcpuclockid`), where `/proc/<pid>/stat` counts in 10 ms ticks. Falls back to the ticks if the clock cannot be read.
pub fn cpu_us(pid: u32) -> u64 {
    #[cfg(target_os = "linux")]
    {
        let mut clock: libc::clockid_t = 0;
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: both calls only write the out-parameters they are given.
        let ok = unsafe {
            libc::clock_getcpuclockid(pid as libc::pid_t, &mut clock) == 0 && libc::clock_gettime(clock, &mut ts) == 0
        };
        if ok {
            return ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000;
        }
    }
    cpu_ms(pid) * 1000
}

/// The machine's busy CPU time so far in microseconds, every core summed: `/proc/stat`'s first
/// line without idle and iowait.
pub fn machine_busy_us() -> u64 {
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let line = stat.lines().next().unwrap_or("");
    let fields: Vec<u64> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
    // user nice system idle iowait irq softirq steal (guest time is inside user and nice).
    let busy: u64 = fields.iter().take(8).enumerate().filter(|&(i, _)| i != 3 && i != 4).map(|(_, v)| v).sum();
    // SAFETY: sysconf only reads a constant.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    busy * 1_000_000 / hz
}

/// CPU in cores over a span: for each watched process and the machine, the mean and the
/// most over any window of `WINDOW_S` seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuUse {
    pub secs: f64,
    /// Name, mean cores, most cores in a window.
    pub rows: Vec<(String, f64, f64)>,
}

impl CpuUse {
    pub const WINDOW_S: f64 = 10.0;

    /// From samples `(seconds since the start, CPU microseconds of each name)` in time order.
    pub fn from_samples(names: &[&str], samples: &[(f64, Vec<u64>)]) -> CpuUse {
        let cores = |a: &(f64, Vec<u64>), b: &(f64, Vec<u64>), k: usize| {
            let secs = b.0 - a.0;
            if secs <= 0.0 { 0.0 } else { b.1[k].saturating_sub(a.1[k]) as f64 / 1e6 / secs }
        };
        let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
            return CpuUse { secs: 0.0, rows: names.iter().map(|n| (n.to_string(), 0.0, 0.0)).collect() };
        };
        let rows = names
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let mean = cores(first, last, k);
                let mut most = 0.0f64;
                let mut j = 0;
                for i in 0..samples.len() {
                    j = j.max(i);
                    while j < samples.len() - 1 && samples[j].0 - samples[i].0 < Self::WINDOW_S {
                        j += 1;
                    }
                    if samples[j].0 - samples[i].0 >= Self::WINDOW_S || i == 0 {
                        most = most.max(cores(&samples[i], &samples[j], k));
                    }
                }
                (name.to_string(), (mean * 100.0).round() / 100.0, (most * 100.0).round() / 100.0)
            })
            .collect();
        CpuUse { secs: last.0 - first.0, rows }
    }

    pub fn line(&self) -> String {
        let rows: Vec<String> =
            self.rows.iter().map(|(n, mean, most)| format!("{n} {mean:.2} (most {most:.2})")).collect();
        format!("cores over {:.0} s, mean (most in {:.0} s): {}", self.secs, Self::WINDOW_S, rows.join(", "))
    }
}

/// Runs `f` while sampling the CPU of `procs` (name, pid) and of the machine (`machine`) once a
/// second.
pub fn watch_cpu<R>(procs: &[(&str, u32)], f: impl FnOnce() -> R) -> (R, CpuUse) {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let start = Instant::now();
    let sample = || {
        let mut v: Vec<u64> = procs.iter().map(|&(_, pid)| cpu_us(pid)).collect();
        v.push(machine_busy_us());
        (start.elapsed().as_secs_f64(), v)
    };
    let (r, samples) = std::thread::scope(|scope| {
        let sampler = scope.spawn(|| {
            let mut samples = vec![sample()];
            let mut next = Instant::now() + Duration::from_secs(1);
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                if Instant::now() >= next {
                    samples.push(sample());
                    next += Duration::from_secs(1);
                }
            }
            samples
        });
        let r = f();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut samples = sampler.join().expect("the CPU sampler");
        samples.push(sample());
        (r, samples)
    });
    let mut names: Vec<&str> = procs.iter().map(|&(n, _)| n).collect();
    names.push("machine");
    (r, CpuUse::from_samples(&names, &samples))
}

/// A process's resident memory in kB by kind, from `/proc/<pid>/smaps`. The binary's own pages:
/// `exe_code` its executable mapping, `exe_ro` its read-only ones (headers, relocation records,
/// read-only data, unwind tables, and the data relocated at start then made read-only),
/// `exe_data` its writable data and the bss after it, and `exe_written` how much of all three
/// is private copies the process wrote (relocated data, data, bss) rather than the file's
/// pages. Then `libs` other files' pages, `heap` the `[heap]` mapping, `stacks` the stacks the
/// kernel names, `anon` the other anonymous mappings (allocator arenas, thread stacks). Empty
/// when it cannot be read.
pub fn rss_parts_kb(pid: u32) -> serde_json::Value {
    let Ok(smaps) = std::fs::read_to_string(format!("/proc/{pid}/smaps")) else { return serde_json::json!({}) };
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
    let exe = exe.to_string_lossy();
    let mut parts = std::collections::BTreeMap::<&str, u64>::new();
    let mut kind = "anon";
    for line in smaps.lines() {
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or("");
        if first.contains('-') && !first.ends_with(':') {
            // A mapping's header: range, perms, offset, dev, inode, then its path if any. The
            // binary's bss is the anonymous mapping right after its last file mapping.
            let perms = words.next().unwrap_or("");
            let path = words.nth(3).unwrap_or("");
            let after_exe = kind.starts_with("exe");
            kind = match path {
                p if !p.is_empty() && p == exe => match perms.as_bytes() {
                    [_, b'w', ..] => "exe_data",
                    [_, _, b'x', ..] => "exe_code",
                    _ => "exe_ro",
                },
                "" if after_exe && perms.starts_with("rw") => "exe_data",
                "[heap]" => "heap",
                p if p.starts_with("[stack") => "stacks",
                p if p.starts_with('/') => "libs",
                _ => "anon",
            };
        } else if first == "Rss:" || (first == "Anonymous:" && kind.starts_with("exe")) {
            let key = if first == "Rss:" { kind } else { "exe_written" };
            *parts.entry(key).or_default() += words.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        }
    }
    serde_json::json!(parts)
}

pub fn rss_anon_kb(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("RssAnon:"))
        .and_then(|r| r.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

pub fn minor_faults(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    // Fields after the command name: state, ppid, pgrp, session, tty, tpgid, flags, minflt.
    after.split_whitespace().nth(7).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Times the threads of a process have been put on a CPU so far (the second-to-last field
/// of each thread's `schedstat` summed): each wake-up of a sleeping thread counts one.
pub fn scheduled_ins(pid: u32) -> u64 {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return 0 };
    dir.flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("schedstat")).ok())
        .filter_map(|s| s.split_whitespace().nth(2).and_then(|v| v.parse::<u64>().ok()))
        .sum()
}

pub fn cpu_split_ms(pid: u32) -> (u64, u64) {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // Fields after the parenthesised command name; utime and stime are the 12th and 13th of those.
    let after = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    let f: Vec<&str> = after.split_whitespace().collect();
    let ticks = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (ticks(11) * 10, ticks(12) * 10) // USER_HZ is 100 on Linux
}

/// CPU time of the whole machine and of the rig's own processes, to tell how much of a
/// measurement's machine time went to something else (another build, another session): the rig
/// shares the machine's cores with whatever else runs.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    /// Busy CPU of all cores since boot (user, nice, system, irq, softirq, steal), ms.
    machine_ms: u64,
    /// CPU of every process in this process's network namespace (the rig: the bench itself, the
    /// mock, the system under test), with their reaped children, ms.
    ours_ms: u64,
    at: Instant,
}

impl Load {
    pub fn now() -> Load {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        let machine_ticks: u64 = stat
            .lines()
            .find_map(|l| l.strip_prefix("cpu "))
            .map(|r| {
                let f: Vec<u64> = r.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                // user nice system idle iowait irq softirq steal: everything but idle and iowait.
                [0, 1, 2, 5, 6, 7].iter().filter_map(|&i| f.get(i)).sum()
            })
            .unwrap_or(0);
        let own_ns = std::fs::read_link("/proc/self/ns/net").ok();
        let mut ours_ticks = 0;
        if let (Some(own_ns), Ok(dir)) = (own_ns, std::fs::read_dir("/proc")) {
            for e in dir.flatten() {
                let name = e.file_name();
                let Some(pid) = name.to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { continue };
                if std::fs::read_link(format!("/proc/{pid}/ns/net")).ok().as_ref() != Some(&own_ns) {
                    continue;
                }
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
                let after = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
                let f: Vec<&str> = after.split_whitespace().collect();
                // utime, stime, cutime, cstime.
                ours_ticks += (11..15).filter_map(|i| f.get(i).and_then(|v| v.parse::<u64>().ok())).sum::<u64>();
            }
        }
        Load { machine_ms: machine_ticks * 10, ours_ms: ours_ticks * 10, at: Instant::now() }
    }

    pub fn wall_since(&self, earlier: &Load) -> Duration {
        self.at.duration_since(earlier.at)
    }

    /// CPU used by processes outside the rig since `earlier`, in ms, and as cores on average.
    /// Processes of the rig that ended without being reaped inside it count as outside.
    pub fn others_since(&self, earlier: &Load) -> (u64, f64) {
        let machine = self.machine_ms.saturating_sub(earlier.machine_ms);
        let ours = self.ours_ms.saturating_sub(earlier.ours_ms);
        let others = machine.saturating_sub(ours);
        let wall = self.at.duration_since(earlier.at).as_secs_f64() * 1000.0;
        (others, if wall > 0.0 { others as f64 / wall } else { 0.0 })
    }
}

/// A real *arr client (Sonarr, Radarr, Lidarr, Whisparr, Readarr) or Python app (Mylar,
/// LazyLibrarian) of the pinned release, started inside the rig.
pub struct Arr {
    pub name: &'static str,
    pub version: String,
    _proc: Proc,
    pub key: String,
    pub port: u16,
    pub data: PathBuf,
    pub ready_after: Duration,
}

impl Arr {
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// The root of the app's API: Lidarr's and Readarr's is v1, the others' v3.
    pub fn api(&self) -> &'static str {
        if matches!(self.name, "lidarr" | "readarr") { "/api/v1" } else { "/api/v3" }
    }

    /// Whether the app is a Python app, whose API is [`Arr::cmd`]'s and whose indexers are
    /// providers.
    pub fn has_providers(&self) -> bool {
        matches!(self.name, "mylar" | "lazylibrarian")
    }

    /// A Python app's API (`GET /api?apikey=…&cmd=…`) with the app's key and `query`.
    pub fn cmd(&self, query: &str) -> String {
        self.url(&format!("/api?apikey={}&{query}", self.key))
    }
}

/// Start the pinned Sonarr (`"sonarr"`), Radarr (`"radarr"`), Lidarr (`"lidarr"`), Whisparr
/// (`"whisparr"`) or Readarr (`"readarr"`) on its data directory at `data`
/// (emptied first when `fresh`), on its usual port, and wait until it answers. Their only
/// outside traffic (metadata and update services) fails on DNS inside the namespace; the API is
/// served regardless.
pub fn start_arr(app: &'static str, data: &Path, fresh: bool) -> Arr {
    let (dir, port, pin_key) = match app {
        "sonarr" => ("Sonarr", 8989, "SONARR_VERSION"),
        "radarr" => ("Radarr", 7878, "RADARR_VERSION"),
        "lidarr" => ("Lidarr", 8686, "LIDARR_VERSION"),
        "whisparr" => ("Whisparr", 6969, "WHISPARR_VERSION"),
        "readarr" => ("Readarr", 8787, "READARR_VERSION"),
        _ => panic!("unknown *arr app {app}"),
    };
    let version = pin(pin_key);
    let bin = root().join(format!("vendor/{app}/{version}/{dir}/{dir}"));
    assert!(bin.exists(), "{dir} {version} is not fetched: run rig/fetch.sh {app}");
    if fresh {
        let _ = std::fs::remove_dir_all(data);
    }
    std::fs::create_dir_all(data).expect("app data dir");
    let started = Instant::now();
    let proc = spawn(
        app,
        Command::new(bin).arg("-nobrowser").arg(format!("-data={}", data.display())),
        &run_dir().join(format!("{app}.log")),
    );
    let ping = format!("http://127.0.0.1:{port}/ping");
    wait_until(dir, Duration::from_secs(120), || http::get(&ping, 1).is_ok_and(|r| r.status == 200));
    let ready_after = started.elapsed();
    let config = std::fs::read_to_string(data.join("config.xml")).expect("app config.xml");
    let key = config
        .split_once("<ApiKey>")
        .and_then(|(_, rest)| rest.split_once("</ApiKey>"))
        .map(|(k, _)| k.to_string())
        .expect("ApiKey in config.xml");
    Arr { name: app, version, _proc: proc, key, port, data: data.to_path_buf(), ready_after }
}

/// The API keys of the Python apps the rig starts, Mylar's and LazyLibrarian's: both refuse one
/// that is not 32 characters. They differ, so a golden can tell them apart.
const PY_APP_KEYS: [&str; 2] = ["d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9", "e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0"];

/// Start the pinned Mylar (`"mylar"`) or LazyLibrarian (`"lazylibrarian"`) on `data`, emptied
/// first, with its API on and only loopback served, and wait until `cmd=listProviders` answers.
/// Their update, TLS and theme checks fail on DNS inside the namespace; the API is served
/// regardless.
pub fn start_py_app(app: &'static str, data: &Path) -> Arr {
    let (version, script, port, key, config) = match app {
        "mylar" => (
            pin("MYLAR_VERSION"),
            "Mylar.py",
            8090,
            PY_APP_KEYS[0],
            "[Interface]\nhttp_host = 127.0.0.1\nhttp_port = 8090\n",
        ),
        "lazylibrarian" => (
            pin("LAZYLIBRARIAN_COMMIT"),
            "LazyLibrarian.py",
            5299,
            PY_APP_KEYS[1],
            "[General]\nlaunch_browser = False\n[WebServer]\nhttp_host = 127.0.0.1\nhttp_port = 5299\n\
             [Telemetry]\ntelemetry_enable = False\n[SearchScan]\nversioncheck_interval = 0\n",
        ),
        _ => panic!("unknown Python app {app}"),
    };
    let dir = root().join(format!("vendor/{app}/{version}"));
    let python = dir.join("venv/bin/python");
    assert!(python.exists(), "{app} {version} is not fetched: run rig/fetch.sh {app}");
    let _ = std::fs::remove_dir_all(data);
    std::fs::create_dir_all(data).expect("app data dir");
    let ini = data.join("config.ini");
    std::fs::write(&ini, format!("{config}[API]\napi_enabled = True\napi_key = {key}\n")).expect("config.ini");
    let mut cmd = Command::new(python);
    cmd.current_dir(dir.join("app")).args([script, "--nolaunch", "--datadir"]).arg(data).arg("--config").arg(&ini);
    if app == "lazylibrarian" {
        cmd.arg("--nojobs");
    }
    let proc = spawn(app, &mut cmd, &run_dir().join(format!("{app}.log")));
    let (key, data) = (key.to_string(), data.to_path_buf());
    let app = Arr { name: app, version, _proc: proc, key, port, data, ready_after: Duration::ZERO };
    let ready_after = wait_every(app.name, Duration::from_secs(60), Duration::from_millis(50), || {
        http::get(&app.cmd("cmd=listProviders"), 1).is_ok_and(|r| r.status == 200)
    });
    Arr { ready_after, ..app }
}

/// `cargo xt pyapps` (in the rig, after `rig/fetch.sh mylar` and `rig/fetch.sh lazylibrarian`):
/// each pinned Python app starts from a fresh data dir and answers its own key only.
pub fn check_py_apps() -> bool {
    let mut ok = true;
    for name in ["mylar", "lazylibrarian"] {
        let app = start_py_app(name, &run_dir().join(format!("pyapp/{name}")));
        let refused =
            |url: &str| http::get(url, 5).is_ok_and(|r| r.body.to_lowercase().contains(r#""success": false"#));
        let own = !refused(&app.cmd("cmd=listProviders"));
        let wrong = refused(&app.cmd("cmd=listProviders").replace(&app.key, &"0".repeat(32)));
        println!(
            "{name} {}: listProviders answered {:.2} s after start; own key {}, wrong key {}",
            app.version,
            app.ready_after.as_secs_f64(),
            if own { "taken" } else { "REFUSED" },
            if wrong { "refused" } else { "TAKEN" }
        );
        ok &= own && wrong;
    }
    ok
}

/// The core every system under test started from here on runs on alone (`OneCore`); `usize::MAX`
/// when none.
static SUT_CORE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

#[cfg(target_os = "linux")]
fn cores_of(tid: libc::pid_t) -> Vec<usize> {
    // SAFETY: an all-zero cpu_set_t is a valid empty set; the call only writes into it.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: `set` is a valid cpu_set_t of the size passed.
    let ok = unsafe { libc::sched_getaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &mut set) } == 0;
    assert!(ok, "sched_getaffinity: {}", std::io::Error::last_os_error());
    // SAFETY: CPU_ISSET only reads the set.
    (0..libc::CPU_SETSIZE as usize).filter(|&c| unsafe { libc::CPU_ISSET(c, &set) }).collect()
}

/// Every core elsewhere: no affinity to read.
#[cfg(not(target_os = "linux"))]
fn cores_of(_tid: libc::pid_t) -> Vec<usize> {
    (0..cores()).collect()
}

/// No affinity to set elsewhere: an error, never a pin silently not made.
#[cfg(not(target_os = "linux"))]
fn set_cores(_tid: libc::pid_t, _cores: &[usize]) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Restrict a thread (0: the calling one) to these cores. Async-signal-safe (one system call), so
/// it may run between fork and exec.
#[cfg(target_os = "linux")]
fn set_cores(tid: libc::pid_t, cores: &[usize]) -> std::io::Result<()> {
    // SAFETY: an all-zero cpu_set_t is a valid empty set.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    for &c in cores {
        // SAFETY: c < CPU_SETSIZE (every core comes from `cores_of`).
        unsafe { libc::CPU_SET(c, &mut set) };
    }
    // SAFETY: `set` is a valid cpu_set_t of the size passed.
    if unsafe { libc::sched_setaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &set) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Restrict every thread a process has now to these cores (threads it starts later inherit the
/// mask of the thread that starts them).
fn set_process_cores(pid: u32, cores: &[usize]) {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).unwrap_or_else(|e| panic!("threads of {pid}: {e}"));
    for t in tasks.flatten() {
        let Some(tid) = t.file_name().to_str().and_then(|n| n.parse::<libc::pid_t>().ok()) else { continue };
        // A thread may end between the listing and the call.
        if let Err(e) = set_cores(tid, cores) {
            assert!(e.raw_os_error() == Some(libc::ESRCH), "affinity of thread {tid} of {pid}: {e}");
        }
    }
}

/// While it lives, every system under test started (dredgr or
/// Prowlarr) runs on one core from its first instruction, and the bench client (this process)
/// and the mock run on the other cores only, so the system has that core to itself as far as
/// the rig goes. Dropping it gives the client and the mock all their cores back.
pub struct OneCore {
    pub core: usize,
    all: Vec<usize>,
}

impl OneCore {
    pub fn take() -> OneCore {
        let all = cores_of(0);
        assert!(
            all.len() >= 2,
            "one core for the system and at least one for the client and mock: this process may use {all:?}"
        );
        // The last core: the first tends to take more of the machine's interrupts.
        let core = *all.last().expect("cores");
        let rest: Vec<usize> = all.iter().copied().filter(|&c| c != core).collect();
        set_process_cores(std::process::id(), &rest);
        set_process_cores(mock_pid(), &rest);
        SUT_CORE.store(core, std::sync::atomic::Ordering::Relaxed);
        OneCore { core, all }
    }

    /// Busy time of this core since boot (everything but idle and iowait), ms: what the system
    /// under test used on it plus what anything else did there (other processes, interrupts).
    pub fn busy_ms(&self) -> u64 {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        let name = format!("cpu{} ", self.core);
        stat.lines()
            .find_map(|l| l.strip_prefix(&name))
            .map(|r| {
                let f: Vec<u64> = r.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                [0, 1, 2, 5, 6, 7].iter().filter_map(|&i| f.get(i)).sum::<u64>() * 10
            })
            .unwrap_or(0)
    }
}

impl Drop for OneCore {
    fn drop(&mut self) {
        SUT_CORE.store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
        set_process_cores(std::process::id(), &self.all);
        set_process_cores(mock_pid(), &self.all);
    }
}

/// The cores a process's first thread may run on, as `/proc` lists them (`0-3`, `3`).
pub fn allowed_cores(pid: u32) -> String {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).map_or_else(String::new, |v| v.trim().to_string())
}

pub fn threads(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/task")).map_or(0, |t| t.count())
}

pub fn files_under(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        let Ok(meta) = std::fs::symlink_metadata(p) else { return };
        if meta.is_dir() {
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                walk(&e.path(), out);
            }
        } else if meta.is_file() {
            out.push(p.to_path_buf());
        }
    }
    let mut out = Vec::new();
    for p in paths {
        walk(p, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// The files a running process has mapped or open: what it read to start, beyond its own
/// directories (shared libraries, for one).
pub fn files_of(pid: u32) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_to_string(format!("/proc/{pid}/maps"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_whitespace().nth(5))
        .filter(|p| p.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten() {
        if let Ok(target) = std::fs::read_link(e.path()) {
            out.push(target);
        }
    }
    out.retain(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()));
    out.sort();
    out.dedup();
    out
}

/// Bytes of this file in the page cache (`mincore` over a read-only mapping, which faults nothing in).
pub fn cached_bytes(path: &Path) -> u64 {
    use std::os::fd::AsRawFd as _;
    let Ok(f) = std::fs::File::open(path) else { return 0 };
    let len = f.metadata().map_or(0, |m| m.len()) as usize;
    if len == 0 {
        return 0;
    }
    // SAFETY: a fresh shared read-only mapping of an open file, only passed to mincore and unmapped.
    let addr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), 0) };
    if addr == libc::MAP_FAILED {
        return 0;
    }
    let page = 4096usize;
    let mut vec = vec![0u8; len.div_ceil(page)];
    // SAFETY: `vec` has one byte per page of the mapping, as mincore requires.
    let ok = unsafe { libc::mincore(addr, len, vec.as_mut_ptr().cast()) } == 0;
    // SAFETY: unmaps exactly the mapping made above.
    unsafe { libc::munmap(addr, len) };
    if !ok {
        return 0;
    }
    (vec.iter().filter(|&&b| b & 1 == 1).count() * page).min(len) as u64
}

/// Drop these files from the page cache without privileges: write back what is dirty, then
/// `POSIX_FADV_DONTNEED`. Pages another running process has mapped stay (the kernel skips mapped
/// pages); the answer is (bytes of the files, bytes still cached afterwards, the files most still
/// cached with their kB), so a cold start can be checked to have been cold.
pub fn evict(files: &[PathBuf]) -> (u64, u64, Vec<(String, u64)>) {
    #[cfg(target_os = "linux")]
    use std::os::fd::AsRawFd as _;
    let (mut total, mut left) = (0u64, 0u64);
    let mut kept: Vec<(String, u64)> = Vec::new();
    for p in files {
        let Ok(f) = std::fs::File::open(p) else { continue };
        total += f.metadata().map_or(0, |m| m.len());
        // SAFETY: plain system calls on an open descriptor.
        #[cfg(target_os = "linux")]
        unsafe {
            let fd = f.as_raw_fd();
            libc::fdatasync(fd);
            libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_DONTNEED);
        }
        drop(f);
        let still = cached_bytes(p);
        if still > 0 {
            left += still;
            kept.push((p.display().to_string(), still / 1024));
        }
    }
    kept.sort_by_key(|k| std::cmp::Reverse(k.1));
    kept.truncate(5);
    (total, left, kept)
}

pub fn storage_read_bytes(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/io"))
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("read_bytes:"))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// The `verify/EXPLAINED.toml` entries named by `ids` (comma separated), as `id: what` lines.
#[cfg(test)]
pub fn explained_text(ids: &str) -> String {
    let explained = std::fs::read_to_string(root().join("verify/EXPLAINED.toml")).expect("EXPLAINED.toml");
    let what = |id: &str| {
        let start = format!("what = \"{id}: ");
        explained
            .lines()
            .find_map(|l| l.strip_prefix(start.as_str()))
            .map(|w| format!("{id}: {}", w.trim_end_matches('"')))
    };
    ids.split(", ").map(|id| what(id).unwrap_or_else(|| id.to_string())).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every task builds the hosts of its own range through [`Range`]: no source file outside
    /// this one builds `127.0.<byte>.{…}` itself for a byte of 10 or more.
    #[test]
    fn own_loopback_ranges_come_only_from_the_table() {
        let (mut sources, mut dirs) = (Vec::new(), vec![root().join("xtask/src")]);
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("xtask source directory") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && path != root().join("xtask/src/rig.rs") {
                    sources.push(path);
                }
            }
        }
        let mut found = Vec::new();
        for path in sources {
            let text = std::fs::read_to_string(&path).expect("source");
            for (i, line) in text.lines().enumerate() {
                for (at, _) in line.match_indices("127.0.") {
                    let rest = &line[at + 6..];
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    let byte: u32 = rest[..digits].parse().unwrap_or(0);
                    if byte >= 10 && rest[digits..].starts_with(".{") {
                        found.push(format!("{}:{}", path.display(), i + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "hosts built outside rig::Range: {found:?}");
    }

    #[test]
    fn the_stepped_clock_only_moves_forward() {
        let dir = std::env::temp_dir().join(format!("dredgr-clock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let data = dir.join("prowlarr");
        let clock = Clock::new(&data);
        let file = dir.join("prowlarr.clock");
        assert_eq!(std::fs::read_to_string(&file).expect("clock file"), "+0\n");
        let target = clock.now() + 3600;
        clock.advance_to(target);
        let offset = clock.offset();
        assert!(clock.now() >= target && clock.now() <= target + 2, "{} against {target}", clock.now());
        assert_eq!(std::fs::read_to_string(&file).expect("clock file"), format!("+{offset}\n"));
        clock.advance_to(target - 600);
        assert_eq!(clock.offset(), offset, "a time real time reaches by itself leaves the offset alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cpu_use_finds_the_mean_and_the_busiest_window() {
        let mut samples = Vec::new();
        let mut used = 0u64;
        for s in 0..=60u64 {
            samples.push((s as f64, vec![used]));
            used += match s {
                0..20 => 1_000_000,
                20..30 => 3_000_000,
                _ => 0,
            };
        }
        let u = CpuUse::from_samples(&["p"], &samples);
        assert_eq!(u.secs, 60.0);
        assert_eq!(u.rows, vec![("p".to_string(), 0.83, 3.0)], "the mean, and a burst the mean hides");
        let short = CpuUse::from_samples(&["p"], &[(0.0, vec![0]), (2.0, vec![3_000_000])]);
        assert_eq!(short.rows, vec![("p".to_string(), 1.5, 1.5)], "a span shorter than a window is its one window");
    }

    #[test]
    fn the_machine_has_been_busy() {
        assert!(machine_busy_us() > 0);
    }

    /// Every `<module>::tests::<name>` an EXPLAINED `compared` field names is a function of that
    /// module, in the crate named right before it (any crate when none is), and every other
    /// `snake_case_name` of three words or more there (a test listed after another) is in the
    /// sources, so deleting a test cannot leave an entry pointing at nothing.
    #[test]
    fn explained_names_only_tests_that_exist() {
        let root = root();
        let crates = [
            ("dredgr-engine", "crates/dredgr-engine/src"),
            ("dredgr-native", "crates/dredgr-native/src"),
            ("dredgr-server", "crates/dredgr-server/src"),
            ("dredgr-mock", "crates/dredgr-mock/src"),
            ("xtask", "xtask/src"),
        ];
        let defines = |src: &str, module: &str, name: &str| {
            let dir = root.join(src);
            let files = if module.is_empty() {
                vec![dir.join("lib.rs"), dir.join("main.rs"), dir.join("tests.rs")]
            } else {
                let path = module.replace("::", "/");
                vec![dir.join(format!("{path}.rs")), dir.join(&path).join("mod.rs"), dir.join(&path).join("tests.rs")]
            };
            let wanted = format!("fn {name}(");
            files.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|text| text.contains(&wanted)))
        };
        fn read_rs(dir: &Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read_rs(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push_str(&std::fs::read_to_string(&path).expect("source"));
                }
            }
        }
        let mut sources = String::new();
        for dir in ["crates", "xtask/src"] {
            read_rs(&root.join(dir), &mut sources);
        }
        let explained = std::fs::read_to_string(root.join("verify/EXPLAINED.toml")).expect("EXPLAINED.toml");
        let mut checked = 0;
        let mut missing = Vec::new();
        for (n, line) in explained.lines().enumerate() {
            let Some(field) = line.strip_prefix("compared = ") else { continue };
            let mut krate = None;
            for word in field.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))) {
                let word = word.trim_end_matches(':');
                if word.is_empty() {
                    continue;
                }
                if let Some(&(_, src)) = crates.iter().find(|(c, _)| *c == word.replace('_', "-")) {
                    krate = Some(src);
                    continue;
                }
                let krate = krate.take();
                let (path, name) = match word.strip_prefix("tests::") {
                    Some(name) => ("", name),
                    None => match word.rsplit_once("::tests::") {
                        Some(found) => found,
                        None => {
                            let bare = word.matches('_').count() >= 2
                                && word.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
                            if bare && !sources.contains(word) {
                                missing.push(format!("line {}: {word}", n + 1));
                            }
                            continue;
                        }
                    },
                };
                let module = crates
                    .iter()
                    .find_map(|(c, _)| path.strip_prefix(&format!("{}::", c.replace('-', "_"))))
                    .unwrap_or(path);
                checked += 1;
                let found = match krate {
                    Some(src) => defines(src, module, name),
                    None => crates.iter().any(|(_, src)| defines(src, module, name)),
                };
                if !found {
                    missing.push(format!("line {}: {word}", n + 1));
                }
            }
        }
        assert!(checked > 50, "only {checked} tests named: the field's form changed");
        assert!(missing.is_empty(), "tests named in verify/EXPLAINED.toml that do not exist:\n{}", missing.join("\n"));
    }
}
