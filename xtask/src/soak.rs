//! `cargo xtask soak`: row I1, dredgr run for a day under a light, varied load with every site
//! going through the mock's faults, sampled every minute (D-143).
//!
//! * `run`: the soak in the foreground for `SOAK_MINUTES` (45 by default), then its report.
//! * `start`: the same detached for `SOAK_MINUTES` (1440 by default); read it later.
//! * `status`: whether it runs, how far it is, the last sample, unexpected answers so far.
//! * `stop`: end it (everything in its namespace).
//! * `report`: the verdict over what was sampled so far (D-143 (5)).
//! * `log [dir]`: row I1 (I1, I1-anon, I1-heap) in `bench/LOG.md` from a finished soak's report
//!   (its directory, or the copy kept under `bench/soak/`).
//!
//! The soaked dredgr carries a heap probe (`rig/heapshim.c`, preloaded, D-195): glibc's count of
//! the bytes in use, so a leak is told apart from memory the allocator keeps after a busy moment.
//!
//! It runs in a network namespace of its own (`RIG_NS=soak`, `rig/ns.sh`), apart from the rig's,
//! on copies of dredgr, the mock and this program in `.rig/soak/bin/` (a rebuild does not change
//! what is soaked); its files are in `.rig/soak/`. Before every new action it checks
//! `.rig/quiet.lock` and idles while a timed measurement holds it (`rig::hold_quiet`).
//!
//! A cycle (10 min) is an active phase, then a quiet window longer than every limit that holds
//! state (the deadline, the upstream pool, the client limit), at whose end dredgr holds no request
//! state: that sample is the one compared across cycles.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::baseline::{self, Profile};
use crate::http::{self, Reply};
use crate::rig;

/// The namespace's name (`RIG_NS`).
const NS: &str = "soak";

/// dredgr's default deadline (D-024): the soak runs as a user's dredgr does.
const DEADLINE_S: u64 = 95;

/// Length of a cycle: the active phase, then the quiet window.
const ACTIVE_S: u64 = 450;
/// Longer than dredgr's client limit (130 s, D-143 (7)), its upstream pool (90 s) and nothing in
/// flight (every request of the active phase has ended before it starts).
const QUIET_S: u64 = 150;

/// How long a client waits for an answer: the deadline and a margin.
const CLIENT_TIMEOUT_S: u64 = DEADLINE_S + 30;

/// Quiet samples taken before this much time has passed are warm-up (D-143 (5)).
const WARM_UP_S: u64 = 3600;

/// The pass rule's memory tolerance: quiet RssAnon after warm-up may span at most this much
/// (D-143 (5)). Set before the 24 h run from session 76's 40 min trial, never fitted to it: its
/// quiet samples rose 7,332 to 8,372 kB (1,040 kB, all within warm-up), and 2 MB is about twice
/// that; a leak of 100 bytes a feed request (217 a cycle, 138 cycles after warm-up: 3 MB)
/// would exceed it (D-144 (4)). The bytes in use (the heap probe, D-195) are held to the same.
const RSS_ANON_TOLERANCE_KB: u64 = 2048;

const API_KEY: &str = "soakkey0123456789abcdef";

/// The heap probe's library in `bin_dir()` and the file it keeps current in `dir()` (D-195).
const HEAPSHIM: &str = "libheapshim.so";
const HEAP_FILE: &str = "heap.json";

/// The soak's indexers: definitions of their own (JSON, HTML), one login site, Generic Torznab
/// (`torznab`), Generic Newznab, and one whose port never accepts.
const PROFILE: Profile = Profile { json: 6, html: 6, spare: 0, spare_kind: "html", login: 1, default_deadline: true, own_definitions: true, torznab: 2, tls: false, dl: 0 };

/// What the mock does to a site for a cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Healthy,
    /// 3 s before the first byte.
    Slow,
    /// The body in four parts, 2 s apart.
    SlowBody,
    /// 429 with `Retry-After: 60`.
    TooManySecs,
    /// 429 with `Retry-After` as an HTTP date 60 s ahead.
    TooManyDate,
    Status500,
    Hang,
    Reset,
    Truncate,
    Challenge,
    Garbage,
}

const FAULTS: [Fault; 10] =
    [Fault::Slow, Fault::SlowBody, Fault::TooManySecs, Fault::TooManyDate, Fault::Status500, Fault::Hang, Fault::Reset, Fault::Truncate, Fault::Challenge, Fault::Garbage];

impl Fault {
    fn name(self) -> &'static str {
        match self {
            Fault::Healthy => "healthy",
            Fault::Slow => "slow",
            Fault::SlowBody => "slow-body",
            Fault::TooManySecs => "429-secs",
            Fault::TooManyDate => "429-date",
            Fault::Status500 => "500",
            Fault::Hang => "hang",
            Fault::Reset => "reset",
            Fault::Truncate => "truncate",
            Fault::Challenge => "challenge",
            Fault::Garbage => "garbage",
        }
    }

    /// Whether every search of a site in this state fails (rather than being answered).
    fn fails(self) -> bool {
        !matches!(self, Fault::Healthy | Fault::Slow | Fault::SlowBody | Fault::Garbage)
    }

    /// The mock settings it adds to a site's own.
    fn apply(self, mut cfg: Value) -> Value {
        let o = cfg.as_object_mut().expect("site config object");
        let set = |o: &mut serde_json::Map<String, Value>, k: &str, v: Value| {
            o.insert(k.to_string(), v);
        };
        match self {
            Fault::Healthy => {}
            Fault::Slow => set(o, "latency_ms", json!(3000)),
            Fault::SlowBody => set(o, "chunk_delay_ms", json!(2000)),
            Fault::TooManySecs => {
                set(o, "status", json!(429));
                set(o, "retry_after_s", json!(60));
            }
            Fault::TooManyDate => {
                set(o, "status", json!(429));
                set(o, "retry_after_date_s", json!(60));
            }
            Fault::Status500 => set(o, "status", json!(500)),
            Fault::Hang => set(o, "fault", json!("hang")),
            Fault::Reset => set(o, "fault", json!("reset")),
            Fault::Truncate => set(o, "fault", json!("truncate")),
            Fault::Challenge => set(o, "fault", json!("challenge")),
            Fault::Garbage => set(o, "fault", json!("garbage")),
        }
        // A fixed answer (the Newznab site's feed) comes before the mock's status and page
        // faults: those need the generated pages.
        if !matches!(self, Fault::Healthy | Fault::Slow | Fault::Hang | Fault::Reset) {
            o.remove("fallback");
        }
        cfg
    }
}

#[derive(Clone)]
struct Ix {
    id: u32,
    site: String,
    /// `json`, `html`, `login`, `torznab`, `newznab`, `never`.
    kind: &'static str,
    /// Never faulted: every answer must be the site's full feed.
    control: bool,
    /// The mock configuration of its healthy site.
    site_cfg: Value,
}

impl Ix {
    fn generic(&self) -> bool {
        matches!(self.kind, "torznab" | "newznab")
    }
}

fn dir() -> PathBuf {
    rig::root().join(".rig/soak")
}

fn bin_dir() -> PathBuf {
    dir().join("bin")
}

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn pid_alive(pid: u32) -> bool {
    pid != 0 && Path::new(&format!("/proc/{pid}")).exists()
}

fn read_pid(path: &Path) -> u32 {
    std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// The soak's driver, if one runs.
fn running() -> Option<u32> {
    let pid = read_pid(&dir().join("run.pid"));
    pid_alive(pid).then_some(pid)
}

pub fn main(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("run") => prepare(false) && launch(false, 45),
        Some("start") => prepare(true) && launch(true, 1440),
        Some("inner") => inner(),
        Some("status") => status(),
        Some("stop") => stop(),
        Some("report") => report(true),
        Some("log") => log(args.get(1).map_or_else(dir, PathBuf::from)),
        _ => {
            eprintln!("usage: cargo xtask soak run|start|status|stop|report|log [dir] (SOAK_MINUTES=n for run and start)");
            false
        }
    }
}

/// Build dredgr and the mock, and copy them and this program to `.rig/soak/bin/`; clear the
/// previous soak's files.
fn prepare(detached: bool) -> bool {
    if let Some(pid) = running() {
        eprintln!("soak: a soak runs already (driver pid {pid}); `cargo xtask soak stop` ends it");
        return false;
    }
    let root = rig::root();
    let built = Command::new(env!("CARGO")).args(["build", "--release", "-p", "dredgr-server", "-p", "dredgr-mock"]).current_dir(&root).status();
    if !built.is_ok_and(|s| s.success()) {
        eprintln!("soak: the release build failed");
        return false;
    }
    let _ = std::fs::remove_dir_all(dir());
    std::fs::create_dir_all(bin_dir()).expect("soak dir");
    // The heap probe preloaded into the soaked dredgr (`rig/heapshim.c`, D-195).
    let shim = Command::new("cc").args(["-O2", "-shared", "-fPIC", "-o"]).arg(bin_dir().join(HEAPSHIM)).arg(root.join("rig/heapshim.c")).arg("-lpthread").status();
    if !shim.is_ok_and(|s| s.success()) {
        eprintln!("soak: could not build rig/heapshim.c with cc");
        return false;
    }
    let me = std::env::current_exe().expect("own path");
    for (from, to) in [(root.join("target/release/dredgr"), "dredgr"), (root.join("target/release/dredgr-mock"), "dredgr-mock"), (me, "xtask")] {
        std::fs::copy(&from, bin_dir().join(to)).unwrap_or_else(|e| panic!("copy {}: {e}", from.display()));
    }
    let up = Command::new(root.join("rig/ns.sh")).arg("up").env("RIG_NS", NS).status();
    if !up.is_ok_and(|s| s.success()) {
        eprintln!("soak: could not bring its namespace up");
        return false;
    }
    eprintln!("soak: {} build of {} copied to {}", if detached { "detached" } else { "foreground" }, rig::git_commit(), bin_dir().display());
    true
}

/// Run the copied program's `inner` inside the soak namespace, in the foreground or detached.
fn launch(detached: bool, default_minutes: u64) -> bool {
    let minutes = std::env::var("SOAK_MINUTES").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(default_minutes);
    let mut cmd = Command::new(rig::root().join("rig/in.sh"));
    cmd.arg(bin_dir().join("xtask")).args(["soak", "inner"]).env("RIG_NS", NS).env("SOAK_MINUTES", minutes.to_string()).env("SOAK_COMMIT", rig::git_commit());
    if !detached {
        let ok = cmd.status().is_ok_and(|s| s.success());
        return report(true) && ok;
    }
    use std::os::unix::process::CommandExt as _;
    let log = std::fs::File::create(dir().join("driver.log")).expect("driver log");
    // SAFETY: setsid is async-signal-safe and allocates nothing.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    };
    cmd.stdin(std::process::Stdio::null()).stdout(log.try_clone().expect("log handle")).stderr(log);
    // Not waited for: it runs on after this process ends, in a session of its own.
    #[allow(clippy::zombie_processes)]
    let child = cmd.spawn().expect("start the soak");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if dir().join("state.json").exists() {
            eprintln!("soak: started for {minutes} min (launcher pid {}); `cargo xtask soak status` shows how it goes", child.id());
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("soak: did not start within 60 s; see {}", dir().join("driver.log").display());
    false
}

/// Whether this process runs in the soak's namespace (not the rig's).
fn in_soak_namespace() -> bool {
    let holder = read_pid(&rig::root().join(format!(".rig/ns-{NS}.pid")));
    let theirs = std::fs::read_link(format!("/proc/{holder}/ns/net")).ok();
    rig::contained() && theirs.is_some() && theirs == std::fs::read_link("/proc/self/ns/net").ok()
}

/// Idle while a timed measurement holds the lock; seconds idled.
fn wait_quiet() -> u64 {
    let path = rig::quiet_lock_path();
    let mut idled = 0;
    loop {
        let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) else { return idled };
        match file.try_lock() {
            Ok(()) => return idled,
            Err(std::fs::TryLockError::WouldBlock) => {
                drop(file);
                std::thread::sleep(Duration::from_secs(5));
                idled += 5;
            }
            Err(_) => return idled,
        }
    }
}

fn lock_held() -> bool {
    let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(rig::quiet_lock_path()) else { return false };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// What `/proc` says of a process: memory in kB, descriptors, threads, CPU in ms.
fn proc_sample(pid: u32) -> Value {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).and_then(|r| r.split_whitespace().next()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    // Descriptors by kind (`socket`, `anon_inode:[eventpoll]`, a file's path, ...), so that a
    // count that moves says what moved.
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten() {
        let target = std::fs::read_link(e.path()).map_or_else(|_| "?".to_string(), |t| t.display().to_string());
        let kind = target.split_once(":[").filter(|(k, _)| *k != "anon_inode").map_or(target.clone(), |(k, _)| k.to_string());
        *kinds.entry(kind).or_default() += 1;
    }
    let fds: u64 = kinds.values().sum();
    json!({
        "pid": pid,
        "alive": pid_alive(pid),
        "rss_kb": field("VmRSS:"),
        "anon_kb": field("RssAnon:"),
        "hwm_kb": field("VmHWM:"),
        "fds": fds,
        "fd_kinds": kinds,
        "threads": rig::threads(pid),
        "cpu_ms": rig::cpu_ms(pid),
    })
}

/// Appends lines to a file of the soak.
struct Lines(Mutex<std::fs::File>);

impl Lines {
    fn open(name: &str) -> Lines {
        Lines(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(dir().join(name)).expect("soak file")))
    }

    fn put(&self, v: &Value) {
        let mut f = self.0.lock().expect("lines lock");
        let _ = writeln!(f, "{v}");
        let _ = f.flush();
    }
}

/// Everything the threads of a run share.
struct Shared {
    base: String,
    ixs: Vec<Ix>,
    started: Instant,
    cycle: AtomicU64,
    quiet: AtomicBool,
    unexpected: AtomicU64,
    /// Answers by class this cycle (`<kind>:<class>`).
    classes: Mutex<BTreeMap<String, u64>>,
    /// Item counts of control sites' feeds, by indexer and request shape: the first answer sets
    /// it, every later one must have it (the Newznab site's count is whatever its fixed feed
    /// gives).
    counts: Mutex<HashMap<(u32, &'static str), usize>>,
    /// Download links from control sites' feeds, for the grabs.
    links: Mutex<Vec<(u32, String)>>,
    events: Lines,
    idled_s: AtomicU64,
}

impl Shared {
    fn count(&self, class: String) {
        *self.classes.lock().expect("classes").entry(class).or_default() += 1;
    }

    fn unexpected(&self, what: &str, detail: Value) {
        self.unexpected.fetch_add(1, Ordering::Relaxed);
        self.count(format!("unexpected:{what}"));
        let mut e = json!({"t": now_s(), "elapsed_s": self.started.elapsed().as_secs(), "cycle": self.cycle.load(Ordering::Relaxed), "what": what});
        if let (Some(o), Value::Object(d)) = (e.as_object_mut(), detail) {
            o.extend(d);
        }
        eprintln!("soak: UNEXPECTED {e}");
        self.events.put(&e);
    }

    fn url(&self, id: u32, params: &str) -> String {
        format!("{}/{id}/api?{params}&apikey={API_KEY}", self.base)
    }
}

fn items(body: &str) -> usize {
    body.matches("<item>").count()
}

/// How a feed request was answered.
fn class_of(r: &Result<Reply, String>) -> &'static str {
    match r {
        Err(_) => "dropped",
        Ok(r) if r.status == 200 && r.body.contains("<rss") => {
            if items(&r.body) > 0 {
                "feed"
            } else {
                "empty"
            }
        }
        Ok(r) if r.status == 200 && r.body.contains("<caps>") => "caps",
        Ok(r) if r.status == 429 && r.body.contains("Indexer is disabled till") && r.header("Retry-After").is_some() => "backoff",
        Ok(r) if r.status == 200 && r.body.contains("<error code=\"900\"") => "error",
        Ok(_) => "other",
    }
}

/// The request shapes of the apps' feed requests.
#[derive(Clone, Copy)]
enum Ask {
    Rss,
    Search,
    Tv,
    Movie,
    /// The second page as the apps ask for it.
    Page2,
    Caps,
}

impl Ask {
    fn name(self) -> &'static str {
        match self {
            Ask::Rss => "rss",
            Ask::Search => "search",
            Ask::Tv => "tv",
            Ask::Movie => "movie",
            Ask::Page2 => "page2",
            Ask::Caps => "caps",
        }
    }

    /// The request as the apps send it: Radarr adds the IMDb id only where the caps list it
    /// (the Torznab and Newznab sites' do, the bench definitions' do not; a definition is
    /// answered empty for a parameter its mode lacks, as Prowlarr answers it).
    fn params(self, generic: bool) -> String {
        let q = baseline::token("soak");
        match self {
            Ask::Rss => "t=search&cat=2000,5000&limit=100&offset=0".to_string(),
            Ask::Search => format!("t=search&q={q}&limit=100&offset=0"),
            Ask::Tv => format!("t=tvsearch&q={q}&season=1&ep=2&cat=5000&limit=100&offset=0"),
            Ask::Movie if generic => format!("t=movie&q={q}&imdbid=tt0133093&cat=2000&limit=100&offset=0"),
            Ask::Movie => format!("t=movie&q={q}&cat=2000&limit=100&offset=0"),
            Ask::Page2 => format!("t=search&q={q}&limit=100&offset=100"),
            Ask::Caps => "t=caps".to_string(),
        }
    }
}

/// One feed request of an app, its answer classed and checked against the site's state.
fn ask(sh: &Shared, ix: &Ix, what: Ask, fault: Fault) {
    let r = http::get(&sh.url(ix.id, &what.params(ix.generic())), CLIENT_TIMEOUT_S);
    let class = class_of(&r);
    sh.count(format!("{}:{}:{}", ix.kind, what.name(), class));
    let detail = || match &r {
        Ok(r) => json!({"site": ix.site, "ask": what.name(), "fault": fault.name(), "class": class, "status": r.status, "ms": r.total_ms().round(), "body": r.body.chars().take(300).collect::<String>()}),
        Err(e) => json!({"site": ix.site, "ask": what.name(), "fault": fault.name(), "class": class, "error": e}),
    };
    let ok = match (what, class) {
        (_, "dropped" | "other") => false,
        (Ask::Caps, "caps") => true,
        // Caps are refused during back-off, as Prowlarr refuses them (D-044's captured
        // signals); a Generic site's are fetched on first need (D-139) and may fail then.
        (Ask::Caps, "backoff") => !ix.control,
        (Ask::Caps, "error") => ix.generic() && !ix.control,
        (Ask::Caps, _) => false,
        (_, "caps") => false,
        // Paged by dredgr: the second page of a definition's search is empty (D-133).
        (Ask::Page2, "empty") if !ix.generic() => true,
        (_, "backoff" | "error") => !ix.control,
        (_, "feed" | "empty") if ix.kind == "never" => false,
        (_, "feed" | "empty") if fault.fails() => false,
        (_, "empty") if fault == Fault::Garbage => true,
        (_, "feed" | "empty") => {
            let n = r.as_ref().map(|r| items(&r.body)).unwrap_or(0);
            if ix.control {
                let mut counts = sh.counts.lock().expect("counts");
                let want = *counts.entry((ix.id, what.name())).or_insert(n);
                if n == want && n > 0 {
                    // Grab links: the definitions' own sites and the Torznab site.
                    if let Ok(r) = &r
                        && ix.kind != "newznab"
                    {
                        let mut links = sh.links.lock().expect("links");
                        for l in enclosures(&r.body).into_iter().take(3) {
                            links.push((ix.id, l));
                        }
                        let len = links.len();
                        if len > 200 {
                            links.drain(..len - 200);
                        }
                    }
                    true
                } else {
                    false
                }
            } else {
                // A faulted site that answers: its full feed, or none past the first page.
                n > 0 || matches!(what, Ask::Page2)
            }
        }
        _ => false,
    };
    if !ok {
        sh.unexpected("answer", detail());
    }
}

/// The download links of a feed (`<enclosure url="...">`), unescaped.
fn enclosures(body: &str) -> Vec<String> {
    body.split("<enclosure url=\"").skip(1).filter_map(|s| s.split('"').next()).map(|l| l.replace("&amp;", "&")).collect()
}

/// A grab through a link from a control site's feed: the torrent, whole.
fn grab(sh: &Shared) {
    let link = {
        let links = sh.links.lock().expect("links");
        if links.is_empty() {
            return;
        }
        links[(sh.started.elapsed().as_millis() as usize) % links.len()].clone()
    };
    match http::get_bytes(&link.1, CLIENT_TIMEOUT_S) {
        Ok((r, body)) if r.status == 200 && body.starts_with(b"d8:announce") && body.ends_with(b"e") => sh.count("grab:ok".into()),
        Ok((r, body)) => sh.unexpected("grab", json!({"indexer": link.0, "status": r.status, "bytes": body.len(), "start": String::from_utf8_lossy(&body[..body.len().min(120)])})),
        Err(e) => sh.unexpected("grab", json!({"indexer": link.0, "error": e})),
    }
}

/// Requests an app gets wrong: each must have its own answer.
fn bad_request(sh: &Shared, n: u64) {
    let id = sh.ixs[0].id;
    let (name, url, want): (&str, String, u16) = match n % 5 {
        0 => ("wrong key", format!("{}/{id}/api?t=search&q=x&apikey=wrongkey", sh.base), 401),
        1 => ("unknown indexer", sh.url(9999, "t=search&q=x"), 404),
        2 => ("unknown function", sh.url(id, "t=nosuch"), 400),
        3 => ("missing function", sh.url(id, "q=x"), 400),
        _ => ("unknown path", format!("{}/nosuch/path?apikey={API_KEY}", sh.base), 404),
    };
    match http::get(&url, 30) {
        Ok(r) if r.status == want => sh.count(format!("bad:{name}")),
        Ok(r) => sh.unexpected("bad request", json!({"case": name, "status": r.status, "want": want})),
        Err(e) => sh.unexpected("bad request", json!({"case": name, "error": e})),
    }
}

/// A client that asks for a search and hangs up before the answer.
fn hang_up(sh: &Shared, ix: &Ix) {
    let addr = sh.base.trim_start_matches("http://");
    let Ok(mut s) = TcpStream::connect(addr) else {
        sh.unexpected("hang-up connect", json!({}));
        return;
    };
    let path = format!("/{}/api?t=search&q={}&apikey={API_KEY}", ix.id, baseline::token("gone"));
    let _ = write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n");
    std::thread::sleep(Duration::from_millis(300));
    drop(s);
    sh.count("hang-up".into());
}

/// Connections that go quiet (silent, an unfinished request head, kept alive after an answer):
/// dredgr must close each about 130 s after it went quiet (D-143 (7)). Returns seconds until each
/// was closed.
fn quiet_connections(sh: &Shared) -> Vec<f64> {
    let addr = sh.base.trim_start_matches("http://").to_string();
    let handles: Vec<_> = (0..6)
        .map(|k| {
            let addr = addr.clone();
            std::thread::spawn(move || -> Result<(String, f64), String> {
                let mut s = TcpStream::connect(&addr).map_err(|e| e.to_string())?;
                let kind = match k % 3 {
                    0 => "silent",
                    1 => {
                        write!(s, "GET /ping HTTP/1.1\r\nHost: {addr}\r\n").map_err(|e| e.to_string())?;
                        "unfinished head"
                    }
                    _ => {
                        write!(s, "GET /ping HTTP/1.1\r\nHost: {addr}\r\n\r\n").map_err(|e| e.to_string())?;
                        "kept alive"
                    }
                };
                let from = Instant::now();
                s.set_read_timeout(Some(Duration::from_secs(160))).map_err(|e| e.to_string())?;
                let mut buf = [0u8; 4096];
                let mut answered = false;
                loop {
                    match s.read(&mut buf) {
                        Ok(0) => return Ok((kind.to_string(), from.elapsed().as_secs_f64())),
                        Ok(n) => answered |= n > 0,
                        Err(e) => return Err(format!("{kind}: {e} after {:.1} s (answered: {answered})", from.elapsed().as_secs_f64())),
                    }
                }
            })
        })
        .collect();
    let mut out = Vec::new();
    for h in handles {
        match h.join().expect("quiet connection thread") {
            Ok((kind, secs)) => {
                out.push((secs * 10.0).round() / 10.0);
                if !(128.0..=140.0).contains(&secs) {
                    sh.unexpected("quiet connection", json!({"kind": kind, "closed_after_s": secs}));
                } else {
                    sh.count(format!("quiet:{kind}"));
                }
            }
            Err(e) => sh.unexpected("quiet connection", json!({"error": e})),
        }
    }
    out
}

/// The fault of site number `i` (0-based among the faulted ones) in cycle `c`: healthy two cycles
/// in three (a site's back-off from a fault ends and steps down before the next, so faults stay
/// faults and are not only back-off answers), else the next of `FAULTS` in its own order.
fn fault_of(i: usize, c: u64) -> Fault {
    let k = c as usize + i;
    if !k.is_multiple_of(3) { Fault::Healthy } else { FAULTS[(k / 3 + i) % FAULTS.len()] }
}

/// The indexers and their sites; the dredgr configuration and definitions written.
fn setup_indexers() -> (Vec<Ix>, PathBuf) {
    let defs = dir().join("defs");
    std::fs::create_dir_all(&defs).expect("defs dir");
    for (file, text) in baseline::definition_files(PROFILE) {
        std::fs::write(defs.join(&file), text).expect("write definition");
    }
    let site = json!({"total": 100});
    let mut ixs = Vec::new();
    let mut id = 0;
    let mut add = |kind: &'static str, site: String, control: bool, site_cfg: Value| {
        id += 1;
        ixs.push(Ix { id, site, kind, control, site_cfg });
    };
    for i in 1..=PROFILE.json {
        add("json", baseline::site_name("json", i, ""), i == 1, json!({"kind": "json", "total": 100}));
    }
    for i in 1..=PROFILE.html {
        add("html", baseline::site_name("html", i, ""), i == 1, json!({"kind": "html", "total": 100}));
    }
    add("login", baseline::site_name("login", 1, ""), true, baseline::login_site("sid=soak0", 100));
    for i in 1..=PROFILE.torznab {
        add("torznab", baseline::site_name("torznab", i, ""), i == 1, json!({"kind": "xml", "total": 150}));
    }
    let page = |name: &str| std::fs::read_to_string(rig::root().join("rig/pages").join(name)).expect("rig page");
    add(
        "newznab",
        "newznab1".into(),
        true,
        json!({"kind": "xml", "total": 0,
            "routes": [{"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page("nzcaps-main.xml")}],
            "fallback": {"status": 200, "content_type": "application/rss+xml; charset=utf-8", "body": page("nz-items.xml")}}),
    );
    add("never", "never1".into(), false, site);
    let indexers: Vec<Value> = ixs
        .iter()
        .map(|ix| {
            let n: usize = ix.site.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap_or(1);
            match ix.kind {
                "json" | "html" | "login" => {
                    let mut v = json!({"id": ix.id, "name": ix.site, "definition": defs.join(format!("dredgrbench{}{n}.yml", ix.kind)), "base_url": baseline::site_url(ix.kind, n, "", PROFILE.tls)});
                    if ix.kind == "login" {
                        v["settings"] = json!(baseline::LOGIN_SETTINGS);
                    }
                    v
                }
                "torznab" => json!({"id": ix.id, "name": ix.site, "torznab": {}, "base_url": baseline::site_url("torznab", n, "", PROFILE.tls)}),
                "newznab" => json!({"id": ix.id, "name": ix.site, "newznab": {}, "base_url": format!("http://127.0.7.1:{}/site/newznab1", rig::MOCK_PORT)}),
                _ => json!({"id": ix.id, "name": ix.site, "definition": rig::root().join("rig/defs/dredgrbenchjson.yml"), "base_url": format!("http://127.0.8.1:{}/site/never1/", rig::MOCK_PORT + 1)}),
            }
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": API_KEY,
        "data_dir": dir().join("data"),
        "indexers": indexers,
    });
    let path = dir().join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write config");
    (ixs, path)
}

/// The soak itself, inside its namespace.
fn inner() -> bool {
    if !in_soak_namespace() {
        eprintln!("soak: `inner` runs only inside the soak namespace (`cargo xtask soak run` or `start`)");
        return false;
    }
    let minutes = std::env::var("SOAK_MINUTES").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(45);
    // Inherited by dredgr (the probe stays out of every other program, D-195).
    // SAFETY: no other thread runs yet.
    unsafe {
        std::env::set_var("LD_PRELOAD", bin_dir().join(HEAPSHIM));
        std::env::set_var("HEAPSHIM_OUT", dir().join(HEAP_FILE));
    }
    std::fs::write(dir().join("run.pid"), std::process::id().to_string()).expect("run.pid");
    let mock = rig::start_mock_with(&bin_dir().join("dredgr-mock"), &dir().join("mock.log"));
    let (ixs, config) = setup_indexers();
    for ix in &ixs {
        if ix.kind != "never" {
            baseline::set_site(&ix.site, ix.site_cfg.clone());
        }
    }
    let sut = rig::start_dredgr_logged(&bin_dir().join("dredgr"), &config, &dir().join("dredgr.log"));
    let pid = sut.proc.pid();
    let started = Instant::now();
    let state = json!({
        "started": now_s(), "minutes": minutes, "commit": std::env::var("SOAK_COMMIT").unwrap_or_default(),
        "dredgr_pid": pid, "mock_pid": mock.pid(), "driver_pid": std::process::id(),
        "dredgr_bytes": std::fs::metadata(bin_dir().join("dredgr")).map_or(0, |m| m.len()),
        "indexers": ixs.iter().map(|i| json!({"id": i.id, "site": i.site, "kind": i.kind, "control": i.control})).collect::<Vec<_>>(),
        "cycle_s": ACTIVE_S + QUIET_S, "deadline_s": DEADLINE_S,
    });
    std::fs::write(dir().join("state.json"), serde_json::to_string_pretty(&state).expect("json")).expect("state.json");
    eprintln!("soak: dredgr pid {pid}, mock pid {}, {} indexers, {minutes} min", mock.pid(), ixs.len());

    let sh = Arc::new(Shared {
        base: sut.base.clone(),
        ixs,
        started,
        cycle: AtomicU64::new(0),
        quiet: AtomicBool::new(false),
        unexpected: AtomicU64::new(0),
        classes: Mutex::new(BTreeMap::new()),
        counts: Mutex::new(HashMap::new()),
        links: Mutex::new(Vec::new()),
        events: Lines::open("events.jsonl"),
        idled_s: AtomicU64::new(0),
    });
    let samples = Arc::new(Lines::open("samples.jsonl"));
    let mock_pid = mock.pid();
    let sample = {
        let sh = sh.clone();
        move |quiet_end: bool| {
            json!({
                "t": now_s(), "elapsed_s": sh.started.elapsed().as_secs(), "cycle": sh.cycle.load(Ordering::Relaxed),
                "phase": if sh.quiet.load(Ordering::Relaxed) { "quiet" } else { "active" }, "quiet_end": quiet_end,
                "lock_held": lock_held(), "unexpected": sh.unexpected.load(Ordering::Relaxed),
                "dredgr": proc_sample(pid), "mock": proc_sample(mock_pid), "driver": proc_sample(std::process::id()),
                "heap": std::fs::read_to_string(dir().join(HEAP_FILE)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null),
            })
        }
    };
    let done = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (done, samples, sample) = (done.clone(), samples.clone(), sample.clone());
        std::thread::spawn(move || {
            let mut next = Instant::now();
            while !done.load(Ordering::Relaxed) {
                if Instant::now() >= next {
                    samples.put(&sample(false));
                    next += Duration::from_secs(60);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })
    };
    let cycles = Lines::open("cycles.jsonl");
    let end = started + Duration::from_secs(minutes * 60);
    let mut c = 0u64;
    let mut dead = false;
    while Instant::now() + Duration::from_secs(ACTIVE_S + QUIET_S) <= end + Duration::from_secs(30) {
        sh.cycle.store(c, Ordering::Relaxed);
        let mark = baseline::log_mark();
        let report = cycle(&sh, c);
        sh.quiet.store(true, Ordering::Relaxed);
        // The cycle's upstream requests, then the mock's log cleared (it is the mock's memory).
        let log = baseline::mock_log_since(mark);
        let mut by_site: BTreeMap<String, u64> = BTreeMap::new();
        for e in &log {
            *by_site.entry(e["site"].as_str().unwrap_or("").to_string()).or_default() += 1;
        }
        let logins = log.iter().filter(|e| e["site"] == "login1" && e["uri"].as_str().is_some_and(|u| u.contains("takelogin.php"))).count();
        let _ = http::request("DELETE", &rig::mock_url("/__mock/log"), &[], None, 10);
        std::thread::sleep(Duration::from_secs(QUIET_S));
        let q = sample(true);
        samples.put(&q);
        let classes = std::mem::take(&mut *sh.classes.lock().expect("classes"));
        cycles.put(&json!({
            "cycle": c, "t": now_s(), "elapsed_s": started.elapsed().as_secs(), "faults": report.0, "quiet_closed_s": report.1,
            "classes": classes, "upstream": by_site, "logins": logins, "idled_s": sh.idled_s.swap(0, Ordering::Relaxed),
            "quiet": q["dredgr"], "quiet_heap": q["heap"],
        }));
        eprintln!(
            "soak: cycle {c} done at {} min: dredgr anon {} kB, live heap {} kB, fds {}, threads {}; unexpected so far {}",
            started.elapsed().as_secs() / 60,
            q["dredgr"]["anon_kb"],
            q["heap"]["live_kb"],
            q["dredgr"]["fds"],
            q["dredgr"]["threads"],
            sh.unexpected.load(Ordering::Relaxed)
        );
        sh.quiet.store(false, Ordering::Relaxed);
        if !pid_alive(pid) {
            sh.unexpected("dredgr ended", json!({"pid": pid}));
            dead = true;
            break;
        }
        c += 1;
    }
    done.store(true, Ordering::Relaxed);
    let _ = sampler.join();
    samples.put(&sample(false));
    drop(sut);
    drop(mock);
    let _ = std::fs::write(dir().join("finished"), now_s().to_string());
    eprintln!("soak: finished after {c} cycles");
    !dead && sh.unexpected.load(Ordering::Relaxed) == 0
}

/// One active phase: the sites set to this cycle's faults, three apps' requests over `ACTIVE_S`,
/// every answer classed. Returns the faults by site and the quiet connections' closing times.
fn cycle(sh: &Arc<Shared>, c: u64) -> (BTreeMap<String, &'static str>, Vec<f64>) {
    let mut faults: HashMap<u32, Fault> = HashMap::new();
    let mut by_site = BTreeMap::new();
    let mut k = 0;
    for ix in &sh.ixs {
        let f = if ix.control || ix.kind == "never" {
            Fault::Healthy
        } else {
            k += 1;
            fault_of(k - 1, c)
        };
        faults.insert(ix.id, f);
        if ix.kind != "never" {
            baseline::set_site(&ix.site, f.apply(ix.site_cfg.clone()));
            by_site.insert(ix.site.clone(), f.name());
        }
    }
    let faults = Arc::new(faults);
    let plan = Plan::new();
    let at = |s: f64| plan.at(s);
    let wait_until = |t: Instant| {
        let now = Instant::now();
        if t > now {
            std::thread::sleep(t - now);
        }
    };
    // Before every new action: idle while a measurement holds the lock (D-197 (6)).
    let go = |s: f64| {
        let idled = plan.go(s, &|| Duration::from_secs(wait_quiet()));
        sh.idled_s.fetch_add(idled.as_secs(), Ordering::Relaxed);
    };
    let mut quiet_closed = Vec::new();
    std::thread::scope(|s| {
        let quiet = s.spawn(|| {
            go(10.0);
            quiet_connections(sh)
        });
        // RSS syncs: three apps, each every indexer at once, 300 ms apart (their requests share
        // one upstream request each, D-066).
        let faults_rss = faults.clone();
        s.spawn(move || {
            std::thread::scope(|s| {
                for round in 0..2 {
                    for app in 0..3 {
                        go(round as f64 * 225.0 + app as f64 * 0.3);
                        for ix in &sh.ixs {
                            let f = faults_rss[&ix.id];
                            s.spawn(move || ask(sh, ix, Ask::Rss, f));
                        }
                    }
                }
            })
        });
        // The login site ends its session halfway (D-134): the next searches log in again.
        let login = sh.ixs.iter().find(|ix| ix.kind == "login").cloned();
        // Searches with fresh words, every 3 s, round the indexers; grabs, bad requests and
        // hang-ups among them.
        let asks = [Ask::Search, Ask::Tv, Ask::Movie, Ask::Search, Ask::Page2, Ask::Caps];
        let mut n = 0u64;
        let mut t = 5.0;
        while t < ACTIVE_S as f64 - 100.0 {
            go(t);
            if let Some(l) = &login
                && (t - 200.0).abs() < 1.5
            {
                let mut cfg = l.site_cfg.clone();
                cfg["session"]["cookie"] = json!(format!("sid=soak{}", c + 1));
                baseline::set_site(&l.site, cfg);
            }
            let ix = &sh.ixs[n as usize % sh.ixs.len()];
            let what = asks[(n as usize / sh.ixs.len() + n as usize) % asks.len()];
            let f = faults[&ix.id];
            s.spawn(move || ask(sh, ix, what, f));
            if n % 10 == 3 {
                s.spawn(|| grab(sh));
            }
            if n % 20 == 7 {
                s.spawn(move || bad_request(sh, n / 20 + c));
            }
            if n % 20 == 13 {
                let ix = &sh.ixs[(n as usize / 20 + c as usize) % sh.ixs.len()];
                s.spawn(move || hang_up(sh, ix));
            }
            n += 1;
            t += 3.0;
        }
        quiet_closed = quiet.join().expect("quiet connections");
    });
    // Whatever is still in flight (a hung site's search waits for the deadline) ended with the
    // scope; the phase lasts at least ACTIVE_S.
    wait_until(at(ACTIVE_S as f64));
    (by_site, quiet_closed)
}

/// A cycle's plan of actions in seconds from its start, on a clock that stops while a timed
/// measurement holds the quiet lock: every later action moves by the time idled, so the plan
/// resumes where it stopped. Without this the actions due meanwhile all fired at once on release:
/// a burst the plan does not have, and once the login site's session reset at the cycle's start
/// and its end at 200 s a few ms apart, between dredgr's login and its retried search (D-197 (6)).
struct Plan {
    t0: Instant,
    /// The time idled so far; held while one thread idles, so a lock hold counts once.
    shift: Mutex<Duration>,
}

impl Plan {
    fn new() -> Plan {
        Plan { t0: Instant::now(), shift: Mutex::new(Duration::ZERO) }
    }

    fn shift(&self) -> Duration {
        *self.shift.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// When the action planned at `s` seconds is due.
    fn at(&self, s: f64) -> Instant {
        self.t0 + Duration::from_secs_f64(s) + self.shift()
    }

    /// Waits until the action at `s` is due and no measurement runs (`quiet` idles until the
    /// lock is free and says how long it idled); the time this call idled.
    fn go(&self, s: f64, quiet: &dyn Fn() -> Duration) -> Duration {
        let mut idled = Duration::ZERO;
        loop {
            let before = self.shift();
            let due = self.at(s);
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
            let mut shift = self.shift.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let this = quiet();
            *shift += this;
            idled += this;
            // Not shifted since this thread's wait (by it or another): the action is due.
            if *shift == before {
                return idled;
            }
        }
    }
}

fn read_lines(name: &str) -> Vec<Value> {
    let Ok(f) = std::fs::File::open(dir().join(name)) else { return Vec::new() };
    std::io::BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok()).collect()
}

fn status() -> bool {
    let state: Value = std::fs::read_to_string(dir().join("state.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    if state.is_null() {
        println!("soak: none started (no {})", dir().join("state.json").display());
        return true;
    }
    let started = state["started"].as_u64().unwrap_or(0);
    let elapsed = now_s().saturating_sub(started);
    let samples = read_lines("samples.jsonl");
    let last = samples.last().cloned().unwrap_or(Value::Null);
    let state_word = match (running(), dir().join("finished").exists()) {
        (Some(_), _) => "running",
        (None, true) => "finished",
        (None, false) => "ended early (driver gone)",
    };
    println!(
        "soak: {state_word}; commit {}, started {} h {} min ago of {} min; {} samples; unexpected so far {}",
        state["commit"].as_str().unwrap_or("?"),
        elapsed / 3600,
        elapsed % 3600 / 60,
        state["minutes"],
        samples.len(),
        last["unexpected"]
    );
    println!(
        "soak: last sample: dredgr anon {} kB, rss {} kB, fds {}, threads {}, cpu {} ms, alive {}",
        last["dredgr"]["anon_kb"], last["dredgr"]["rss_kb"], last["dredgr"]["fds"], last["dredgr"]["threads"], last["dredgr"]["cpu_ms"], last["dredgr"]["alive"]
    );
    true
}

fn stop() -> bool {
    if let Some(pid) = running() {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
    let down = Command::new(rig::root().join("rig/ns.sh")).arg("down").env("RIG_NS", NS).status();
    println!("soak: stopped");
    down.is_ok_and(|s| s.success())
}

/// Least-squares slope of y over x.
fn slope(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let (mx, my) = (points.iter().map(|p| p.0).sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n);
    let (num, den) = points.iter().fold((0.0, 0.0), |(a, b), p| (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx).powi(2)));
    if den == 0.0 { 0.0 } else { num / den }
}

/// Row I1 in `bench/LOG.md` and `bench/log.jsonl` from a finished soak's `report.json` and
/// `state.json` in `from` (the soak's directory, or its copy under `bench/soak/`).
fn log(from: PathBuf) -> bool {
    let read = |name: &str| std::fs::read_to_string(from.join(name)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let (Some(r), Some(state)) = (read("report.json"), read("state.json")) else {
        eprintln!("soak: no report.json and state.json in {}", from.display());
        return false;
    };
    let commit = r["commit"].as_str().unwrap_or("").to_string();
    let started = state["started"].as_u64().unwrap_or(0);
    let date = Command::new("date").args(["-u", "-d", &format!("@{started}"), "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    let mut run = crate::stats::Run {
        date: String::from_utf8_lossy(&date.stdout).trim().to_string(),
        commit: commit.clone(),
        system: "dredgr".into(),
        version: format!("{} ({commit})", env!("CARGO_PKG_VERSION")),
        rows: Vec::new(),
        load: None,
        last_others: (0, 0.0),
        tag: String::new(),
    };
    let growth = |k: &str| r[k].as_array().and_then(|a| Some(a.get(1)?.as_f64()? - a.first()?.as_f64()?));
    let answers: u64 = r["answers"].as_object().map_or(0, |o| o.values().filter_map(Value::as_u64).sum());
    let hours = r["elapsed_s"].as_f64().unwrap_or(0.0) / 3600.0;
    let scenario = format!("soak with fault mix, {hours:.1} h, unexpected answers");
    run.value(
        "I",
        "I1",
        &scenario,
        "count",
        r["unexpected"].as_f64().unwrap_or(0.0),
        json!({"pass": r["pass"], "cycles": r["cycles"], "answers": answers, "dredgr_panics": r["dredgr_panics"], "same_pid": r["same_pid"],
               "warm_fds": r["warm_dredgr_fds"], "warm_threads": r["warm_dredgr_threads"], "dredgr_cores_avg": r["dredgr_cores_avg"],
               "cores_avg_all_three": r["cores_avg_all_three"], "dredgr_hwm_kb": r["dredgr_hwm_kb"], "source": from.display().to_string()}),
    );
    if let Some(g) = growth("warm_dredgr_anon_kb") {
        run.value("I", "I1-anon", "soak: growth of quiet RssAnon after the 1 h warm-up", "kB", g,
            json!({"span_kb": r["warm_dredgr_anon_kb"], "slope_kb_per_h": r["warm_anon_slope_kb_per_h"], "tolerance_kb": r["anon_tolerance_kb"]}));
    }
    if let Some(g) = growth("warm_heap_live_kb") {
        run.value("I", "I1-heap", "soak: growth of quiet bytes in use (glibc) after the 1 h warm-up", "kB", g,
            json!({"span_kb": r["warm_heap_live_kb"], "slope_kb_per_h": r["warm_heap_slope_kb_per_h"], "tolerance_kb": r["anon_tolerance_kb"]}));
    }
    run.append(&rig::root().join("bench"), "`cargo xtask soak` (row I1, D-143): dredgr for the planned time in a namespace of its own under three simulated apps, every site through the mock's faults; quiet samples at each cycle's end. `cargo xt soak log` wrote these rows from the soak's report.");
    true
}

/// The verdict over the samples so far (D-143 (5)), printed and written to `report.json`.
fn report(print: bool) -> bool {
    let state: Value = std::fs::read_to_string(dir().join("state.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let samples = read_lines("samples.jsonl");
    let cycles = read_lines("cycles.jsonl");
    let events = read_lines("events.jsonl");
    if state.is_null() || samples.is_empty() {
        eprintln!("soak: nothing to report");
        return false;
    }
    let pid = state["dredgr_pid"].as_u64().unwrap_or(0);
    let panics = |name: &str| std::fs::read_to_string(dir().join(name)).unwrap_or_default().matches("panicked at").count();
    let (dredgr_panics, mock_panics) = (panics("dredgr.log"), panics("mock.log"));
    let same_pid = samples.iter().all(|s| s["dredgr"]["pid"].as_u64() == Some(pid) && s["dredgr"]["alive"] == true);
    let quiet: Vec<&Value> = samples.iter().filter(|s| s["quiet_end"] == true).collect();
    let warm: Vec<&Value> = quiet.iter().copied().filter(|s| s["elapsed_s"].as_u64().unwrap_or(0) >= WARM_UP_S).collect();
    let span = |v: &[&Value], who: &str, f: &str| -> Option<(u64, u64)> {
        let xs: Vec<u64> = v.iter().filter_map(|s| s[who][f].as_u64()).collect();
        Some((*xs.iter().min()?, *xs.iter().max()?))
    };
    let all_quiet = |who: &str, f: &str| span(&quiet, who, f);
    let warm_span = |f: &str| span(&warm, "dredgr", f);
    let anon_points: Vec<(f64, f64)> = warm.iter().filter_map(|s| Some((s["elapsed_s"].as_f64()? / 3600.0, s["dredgr"]["anon_kb"].as_f64()?))).collect();
    let fds_steady = warm_span("fds").is_none_or(|(a, b)| a == b);
    let threads_steady = warm_span("threads").is_none_or(|(a, b)| a == b);
    let anon_ok = warm_span("anon_kb").is_none_or(|(a, b)| b - a <= RSS_ANON_TOLERANCE_KB);
    // Bytes in use by glibc's count (D-195): every warm quiet sample must carry it.
    let heap_span = |v: &[&Value]| span(v, "heap", "live_kb");
    let heap_points: Vec<(f64, f64)> = warm.iter().filter_map(|s| Some((s["elapsed_s"].as_f64()? / 3600.0, s["heap"]["live_kb"].as_f64()?))).collect();
    let heap_ok = heap_points.len() == warm.len() && heap_span(&warm).is_none_or(|(a, b)| b - a <= RSS_ANON_TOLERANCE_KB);
    let last = samples.last().expect("a sample");
    let elapsed_s = last["elapsed_s"].as_u64().unwrap_or(0);
    let cpu_ms = last["dredgr"]["cpu_ms"].as_u64().unwrap_or(0) + last["mock"]["cpu_ms"].as_u64().unwrap_or(0) + last["driver"]["cpu_ms"].as_u64().unwrap_or(0);
    let mut classes: BTreeMap<String, u64> = BTreeMap::new();
    for c in &cycles {
        for (k, v) in c["classes"].as_object().into_iter().flatten() {
            *classes.entry(k.clone()).or_default() += v.as_u64().unwrap_or(0);
        }
    }
    let enough = !warm.is_empty();
    let pass = dredgr_panics == 0 && same_pid && events.is_empty() && enough && fds_steady && threads_steady && anon_ok && heap_ok;
    let r = json!({
        "commit": state["commit"], "minutes_planned": state["minutes"], "elapsed_s": elapsed_s, "cycles": cycles.len(), "samples": samples.len(),
        "dredgr_panics": dredgr_panics, "mock_panics": mock_panics, "same_pid": same_pid, "unexpected": events.len(),
        "quiet_samples": quiet.len(), "quiet_after_warm_up": warm.len(),
        "quiet_dredgr_anon_kb": all_quiet("dredgr", "anon_kb"), "quiet_dredgr_rss_kb": all_quiet("dredgr", "rss_kb"),
        "quiet_dredgr_fds": all_quiet("dredgr", "fds"), "quiet_dredgr_threads": all_quiet("dredgr", "threads"),
        "quiet_mock_anon_kb": all_quiet("mock", "anon_kb"), "quiet_mock_fds": all_quiet("mock", "fds"),
        "warm_dredgr_anon_kb": warm_span("anon_kb"), "warm_dredgr_fds": warm_span("fds"), "warm_dredgr_threads": warm_span("threads"),
        "warm_anon_slope_kb_per_h": (slope(&anon_points) * 10.0).round() / 10.0,
        "quiet_heap_live_kb": heap_span(&quiet), "warm_heap_live_kb": heap_span(&warm),
        "warm_heap_slope_kb_per_h": (slope(&heap_points) * 10.0).round() / 10.0, "heap_measured": heap_points.len() == warm.len() && enough,
        "dredgr_hwm_kb": last["dredgr"]["hwm_kb"], "dredgr_cpu_ms": last["dredgr"]["cpu_ms"],
        "cores_avg_all_three": if elapsed_s > 0 { ((cpu_ms as f64 / 1000.0 / elapsed_s as f64) * 10000.0).round() / 10000.0 } else { 0.0 },
        "dredgr_cores_avg": if elapsed_s > 0 { ((last["dredgr"]["cpu_ms"].as_f64().unwrap_or(0.0) / 1000.0 / elapsed_s as f64) * 10000.0).round() / 10000.0 } else { 0.0 },
        "answers": classes,
        "anon_tolerance_kb": RSS_ANON_TOLERANCE_KB,
        "pass": pass,
    });
    let _ = std::fs::write(dir().join("report.json"), serde_json::to_string_pretty(&r).expect("json"));
    if print {
        println!("{}", serde_json::to_string_pretty(&r).expect("json"));
        if !enough {
            println!("soak: no quiet sample after the {} min warm-up yet: no verdict", WARM_UP_S / 60);
        }
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measurement during the plan moves every later action by the time idled, counted once
    /// however many threads waited, and an action waiting meanwhile fires at its moved time, not
    /// at once on release (D-197 (6)).
    #[test]
    fn a_pause_moves_the_rest_of_the_plan() {
        let ms = Duration::from_millis;
        let plan = Plan::new();
        // The lock held once, for 300 ms: the first caller to look idles it.
        let held = AtomicBool::new(true);
        let quiet = || {
            if held.swap(false, Ordering::SeqCst) {
                std::thread::sleep(ms(300));
                ms(300)
            } else {
                Duration::ZERO
            }
        };
        let fired = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for at in [0.0, 0.1] {
                let (plan, quiet, fired) = (&plan, &quiet, &fired);
                s.spawn(move || {
                    plan.go(at, quiet);
                    fired.lock().unwrap().push((at, plan.t0.elapsed()));
                });
            }
        });
        assert_eq!(plan.shift(), ms(300), "one hold, counted once");
        for (at, when) in fired.into_inner().unwrap() {
            // Due at `at` + 300 ms; the one at 0.1 s must not fire on release (~300 ms).
            assert!(when >= Duration::from_secs_f64(at) + ms(300), "the action at {at} s fired at {when:?}");
            assert!(when < Duration::from_secs_f64(at) + ms(450), "the action at {at} s fired late, at {when:?}");
        }
        assert_eq!(plan.at(1.0), plan.t0 + ms(1300));
    }

    /// Every faulted site goes through every fault, and is healthy two cycles in three.
    #[test]
    fn every_site_meets_every_fault() {
        for i in 0..12 {
            let seen: Vec<Fault> = (0..30).map(|c| fault_of(i, c)).collect();
            assert_eq!(seen.iter().filter(|f| **f == Fault::Healthy).count(), 20);
            for f in FAULTS {
                assert!(seen.contains(&f), "site {i} never meets {f:?}");
            }
        }
    }

    #[test]
    fn slope_of_a_line() {
        assert!((slope(&[(0.0, 1.0), (1.0, 3.0), (2.0, 5.0)]) - 2.0).abs() < 1e-9);
    }
}
