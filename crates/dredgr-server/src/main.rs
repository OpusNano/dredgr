//! `dredgr`: the indexer manager service.
//!
//! ```text
//! dredgr --config dredgr.json
//! dredgr import <prowlarr-backup.zip> --config dredgr.json
//! dredgr restore <dredgr-backup.zip> --config dredgr.json
//! DREDGR_DATA_DIR=/data DREDGR_API_KEY=... dredgr --listen 0.0.0.0:9696
//! ```
//!
//! The config file is optional when `DREDGR_*` environment variables or flags give the data
//! directory; they give the service settings over the file's, a flag over a variable (OP-a3,
//! D-261, `config::Launch`).
//!
//! `import` writes a Prowlarr backup into the store of a dredgr that holds no indexers or apps
//! yet (dredgr stopped: a running one holds the store), prints what it imported and what not,
//! and exits (IM-b2, D-192). `restore` puts a backup `GET /backup` made in place of the store,
//! with dredgr stopped, after the checks `POST /restore` makes (OP-a1, D-259): for a backup too
//! large for the route, or a store that no longer opens.
//!
//! Start-up order (`docs/DESIGN.md` 2, "Startup rule", and 3.8): read the small configuration
//! file, open the store (migrating it if this build's schema is newer), write the file's
//! indexers to it and read every indexer back (D-160) with the sessions they keep (D-161) and
//! their back-off and status (D-169), and the settings set through the API (D-173), bind the
//! socket, answer. Definitions are
//! compiled in the background afterwards, or on the first request that needs one (D-030).

use std::collections::HashMap;
use std::sync::Arc;

use dredgr_server::api::{self, Snapshot, State, System};
use dredgr_server::catalogue::Catalogue;
use dredgr_server::config::{Command, Launch, ServiceConfig};
use dredgr_server::indexer::Indexer;
use dredgr_server::links::LinkKey;
use dredgr_server::settings::{Name, Settings, Source};
use dredgr_server::store::{Current, Saver, Store};
use dredgr_server::transport::HostQueue;
use dredgr_server::tz::LocalZone;

/// What `--help` prints and a refused command line is told.
const USAGE: &str = "usage: dredgr [--config <file.json>] [flags]\n       dredgr import <prowlarr-backup.zip> [--config <file.json>] [flags]\n       dredgr restore <dredgr-backup.zip> [--config <file.json>] [flags]\nflags: --data-dir <dir> --listen <address:port> --url-base <path> --deadline-s <s> --certificate-validation <enabled|disabledForLocalAddresses|disabled> --global-proxy <json> --definitions-url <url> --history-days <days> --log-level <error|warn|info|debug> --backup-folder <dir> --backup-interval-days <days> --backup-retention-days <days>; each also DREDGR_<NAME> (DREDGR_CONFIG, DREDGR_DATA_DIR, DREDGR_LISTEN, ...) and, with DREDGR_API_KEY, the config file's keys; a flag wins over a variable, a variable over the file";

fn usage(why: &str) -> ! {
    eprintln!("dredgr: {why}\n{USAGE}");
    std::process::exit(2);
}

/// `dredgr --version`: the crate's version, and the commit when the build was given one
/// (`DREDGR_COMMIT`, set by `cargo xtask package`, D-265).
fn version() -> String {
    match option_env!("DREDGR_COMMIT") {
        Some(commit) if !commit.is_empty() => format!("dredgr {} ({commit})", env!("CARGO_PKG_VERSION")),
        _ => format!("dredgr {}", env!("CARGO_PKG_VERSION")),
    }
}

/// The static build's allocator (MU-b, D-310): musl's own took twice the CPU a search (a lock on
/// every call, freed blocks unmapped and faulted in again). Its arenas are committed as used, not
/// ahead (`MI_DEFAULT_ARENA_EAGER_COMMIT`, `.cargo/config.toml`). glibc's: `alloc::tune`.
#[cfg(target_env = "musl")]
#[global_allocator]
static MIMALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let started = std::time::SystemTime::now();
    dredgr_server::indexer::start_grace(started);
    dredgr_server::alloc::tune();
    let (command, launch) = Launch::read(std::env::args_os().skip(1), std::env::vars_os()).unwrap_or_else(|why| usage(&why));
    if command == Command::Version {
        println!("{}", version());
        return;
    }
    if command == Command::Help {
        println!("{USAGE}\nalso: dredgr --version, dredgr --help");
        return;
    }
    let config = match ServiceConfig::assemble(&launch) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dredgr: {e}");
            std::process::exit(1);
        }
    };
    if let Command::Import(backup) = &command {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
        match runtime.block_on(dredgr_server::import::apply::command(&config, backup, dredgr_server::indexer::unix_now())) {
            Ok(report) => print!("{report}"),
            Err(e) => {
                eprintln!("dredgr: import: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Command::Restore(backup) = &command {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
        match runtime.block_on(restore_command(config, launch.config.as_deref(), backup)) {
            Ok(report) => print!("{report}"),
            Err(e) => {
                eprintln!("dredgr: restore: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(windows)]
    if command == Command::Service {
        match dredgr_server::service::dispatch(move || run(config, launch, started)) {
            Ok(code) => std::process::exit(code),
            Err(why) => usage(&why),
        }
    }
    #[cfg(unix)]
    {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build().expect("tokio runtime");
        match runtime.block_on(serve(config, launch, workers, started)) {
            Err(e) => {
                dredgr_server::log!(Error, "{e}");
                std::process::exit(1);
            }
            Ok(()) => restart(),
        }
    }
    #[cfg(windows)]
    std::process::exit(run(config, launch, started));
}

/// Start again: the same program with the same arguments and environment, in this process
/// (a restore, D-259). The sockets and files are closed on the way (all opened close-on-exec).
/// `execv` itself: `std::process::Command` cost ~18 KB of binary (D-259).
#[cfg(unix)]
fn restart() -> ! {
    use std::os::unix::ffi::OsStrExt as _;
    let args: Vec<std::ffi::CString> = std::env::args_os().filter_map(|a| std::ffi::CString::new(a.as_bytes()).ok()).collect();
    let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    // The running program's file, also when a new version has replaced it on disk since.
    #[cfg(target_os = "linux")]
    let program: &std::ffi::CStr = c"/proc/self/exe";
    // macOS has no `/proc` (V13-c1, D-447): the path it was started from (`_NSGetExecutablePath`),
    // so a new version put in its place since is the one started.
    #[cfg(not(target_os = "linux"))]
    let exe = match std::env::current_exe().map(|p| std::ffi::CString::new(std::os::unix::ffi::OsStringExt::into_vec(p.into_os_string()))) {
        Ok(Ok(p)) => p,
        _ => {
            dredgr_server::log!(Error, "starting again: the program's path is unknown");
            std::process::exit(1);
        }
    };
    #[cfg(not(target_os = "linux"))]
    let program = exe.as_c_str();
    // SAFETY: `program` is a NUL-terminated string and `argv` a null-terminated array of them,
    // all outliving the call; `execv` returns only when it failed.
    unsafe { libc::execv(program.as_ptr(), argv.as_ptr()) };
    dredgr_server::log!(Error, "starting again: {}", std::io::Error::last_os_error());
    std::process::exit(1);
}

/// Serve until stopped (the stop task exits, status 0) or failed (the exit status, 1). Windows
/// has no `exec`: a restore's start again (D-259) serves again in this process, on a new runtime
/// (every task of the last run ended with its own), with the configuration read again, so the
/// console's Ctrl-C and the service manager keep the process they started (D-444).
#[cfg(windows)]
fn run(mut config: ServiceConfig, launch: Launch, started: std::time::SystemTime) -> i32 {
    loop {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build().expect("tokio runtime");
        if let Err(e) = runtime.block_on(serve(config, launch.clone(), workers, started)) {
            dredgr_server::log!(Error, "{e}");
            return 1;
        }
        runtime.shutdown_timeout(std::time::Duration::from_secs(5));
        config = match ServiceConfig::assemble(&launch) {
            Ok(c) => c,
            Err(e) => {
                dredgr_server::log!(Error, "starting again: {e}");
                return 1;
            }
        };
    }
}

/// `dredgr restore`: with no dredgr running on the data directory, the backup checked and
/// staged as `POST /restore` does, then put in place at once.
async fn restore_command(config: ServiceConfig, config_path: Option<&std::path::Path>, backup: &std::path::Path) -> Result<String, String> {
    use dredgr_server::backup;
    // A running dredgr holds the store; one that does not open (damaged) is what a restore is for.
    match Store::open(&config.data_dir) {
        Ok(store) => store.close().await,
        Err(e @ dredgr_server::store::Error::InUse) => return Err(e.to_string()),
        Err(e) => eprintln!("dredgr: restore: the store as it is: {e}; replacing it"),
    }
    let zip = std::fs::read(backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    let bytes = config_path.map(|p| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))).transpose()?;
    let data_dir = config.data_dir.clone();
    let now = dredgr_server::indexer::unix_now();
    let s = backup::stage(zip.into(), &data_dir, Some(backup::Next { config, bytes }), now).await.map_err(|e| e.to_string())?;
    let applied = backup::apply_staged(&data_dir)?.ok_or("the staged backup is gone")?;
    let config_file = match s.config_file {
        backup::ConfigFile::Same => "the same as the one in use",
        backup::ConfigFile::Differs => "different from the one in use, which stays",
        backup::ConfigFile::Absent => "not in the backup",
        backup::ConfigFile::NoneInUse => "in the archive only (dredgr runs without a config file)",
    };
    Ok(format!(
        "restored the backup made {} by dredgr {}: {} indexer(s), {} app(s), {} tag(s), {} proxy(ies); download-link key {}; {} custom and {} downloaded definition(s); its config file {config_file}; the replaced files kept as *{}\n",
        s.made,
        s.made_by,
        s.indexers,
        s.apps,
        s.tags,
        s.proxies,
        if s.link_key { "restored" } else { "kept (not in the backup)" },
        s.custom_definitions,
        s.upstream_definitions,
        applied.kept_as
    ))
}

/// Serve until a restore asks to start again (`Ok`), or fail.
async fn serve(mut config: ServiceConfig, launch: Launch, workers: usize, started: std::time::SystemTime) -> Result<(), String> {
    // The log file first, so it holds all that follows (OP-a2, D-260); at `info` until the
    // settings are read.
    let logs = dredgr_server::log::dir(&config.data_dir);
    if let Err(e) = dredgr_server::log::to_file(&logs) {
        dredgr_server::log!(Warn, "the log file in {}: {e}; lines go to stdout only", logs.display());
    }
    if !launch.ignored.is_empty() {
        dredgr_server::log!(Warn, "environment variables that are no dredgr setting, ignored: {}", launch.ignored.join(", "));
    }
    // A restore staged before (D-259) is put in place before anything is read.
    if let Some(applied) = dredgr_server::backup::apply_staged(&config.data_dir).map_err(|e| format!("restoring the staged backup: {e}"))? {
        dredgr_server::log!(Info, "the staged backup restored; the files it replaced are kept as *{}", applied.kept_as);
    }
    let store = Store::open(&config.data_dir).map_err(|e| e.to_string())?;
    // The file's indexers into the store; the snapshot from everything the store holds.
    let file = std::mem::take(&mut config.indexers);
    let file_proxies: Vec<_> = config.proxies.iter().map(|p| p.configured()).collect();
    let start = store
        .call(move |c| dredgr_server::store::read_start(c, &file, &file_proxies, dredgr_server::indexer::unix_now()))
        .await
        .map_err(|e| e.to_string())??;
    // What the start's reads and writes freed on the store's thread, given back (D-328).
    store.trim();
    let dredgr_server::store::Start { indexers: stored, indexers_done: done, proxies, proxies_done, sessions, mut statuses, mut uses, settings, api_key: stored_key, prowlarr_link_key, user, logins } = start;
    if !done.is_empty() {
        dredgr_server::log!(Info, "indexers from the config file: {} added, {} changed, {} removed", done.added, done.changed, done.removed);
    }
    if proxies_done != Default::default() {
        dredgr_server::log!(Info, "proxies from the config file: {} added, {} changed, {} removed", proxies_done.added, proxies_done.changed, proxies_done.removed);
    }
    let proxies = dredgr_server::proxy::Proxies::new(proxies);
    if sessions.dropped > 0 {
        dredgr_server::log!(Info, "{} saved session(s) dropped: their indexer's site or settings changed", sessions.dropped);
    }
    let settings = Settings::resolve(&config.settings(), &settings)?;
    dredgr_server::log::set_level(settings.values.log_level);
    let api_key = dredgr_server::settings::api_key(config.api_key.as_deref(), stored_key)?;
    let api_key_given = config.api_key_given().map(|(_, source)| source);
    // An unreadable user is no user: the GUI then asks for the key and a new login (D-382).
    let user = user.and_then(|(name, hash)| {
        dredgr_server::auth::User::from_rows(name, &hash).map_err(|why| dredgr_server::log!(Error, "the GUI's login is not used: {why}; set one again (PUT /dredgr/v1/auth with the API key)")).ok()
    });
    // The login sessions count only under `forms` with a user; any other start ends them, so a
    // method changed at start (file, env, flag) ends them as a change through the API does (D-383).
    let logins = if settings.values.authentication_method == dredgr_server::auth::Method::Forms && user.is_some() {
        dredgr_server::auth::logins::Logins::new(logins)
    } else {
        if !logins.is_empty() {
            store.submit(|c| {
                if let Err(e) = dredgr_server::store::logins::clear(c) {
                    dredgr_server::log!(Warn, "ending the GUI's login sessions in the store: {e}");
                }
            });
        }
        Default::default()
    };
    let values = settings.values.clone();
    let mut kept = sessions.sessions;
    let saver = Saver::new(store.clone());
    let listener = api::listen(values.listen).map_err(|e| {
        let set = match settings.source(Name::Listen) {
            Source::Api => " (set through the API; `listen` in the config file, DREDGR_LISTEN or --listen wins over it)".to_string(),
            Source::Default => String::new(),
            given => format!(" (set by {})", Name::Listen.given_as(given)),
        };
        format!("cannot listen on {}{set}: {e}", values.listen)
    })?;
    let zone = LocalZone::from_host().unwrap_or_else(|e| {
        dredgr_server::log!(Warn, "time zone: {e}; using UTC");
        LocalZone::utc()
    });
    let links = LinkKey::load_or_create(&config.data_dir.join("link.key")).map_err(|e| format!("download-link key: {e}"))?;
    let definition_dirs = config.definition_dirs();
    let validation = dredgr_server::tls::Shared::from(values.certificate_validation);
    let global_proxy = dredgr_server::proxy::Shared::from(values.global_proxy.clone());
    let indexers: HashMap<u32, Arc<Indexer>> = stored
        .into_iter()
        .map(|c| {
            let id = c.id;
            let by = proxies.carriage(id, &c.tags);
            (id, Arc::new(Indexer::new(c).validating(validation.clone()).globally(global_proxy.clone()).by(by).saving(&saver, kept.remove(&id), statuses.remove(&id), uses.remove(&id))))
        })
        .collect();
    let system = System { limits: Default::default(), started, data_dir: config.data_dir.clone(), store: Some(store.clone()), catalogue: Arc::new(Catalogue::new(definition_dirs)), saver: Some(Arc::clone(&saver)), apps: dredgr_server::transport::Transport::default().validating(validation.clone()).globally(global_proxy.clone()), validation, settings: std::sync::Mutex::new(settings), listen: values.listen, edit: Default::default(), sync: Default::default(), syncs: Default::default(), app_status: std::sync::Mutex::new(dredgr_server::sync::status::Apps::new(started.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))), clock: Default::default(), api_key_given, proxies: std::sync::Mutex::new(proxies), global_proxy, definitions: Default::default(), launch: Some(launch), restart: Default::default(), prowlarr_links: std::sync::RwLock::new(prowlarr_link_key.as_deref().and_then(dredgr_server::links::ProwlarrLinks::new)), health_seen: Default::default(), auth: dredgr_server::auth::Auth::new(user).holding(logins), backups: Default::default() };
    let state = Arc::new(State { api_key, deadline: values.deadline().into(), url_base: values.url_base, config: Current::new(Snapshot { indexers }), hosts: HostQueue::default(), zone, links, system });
    // The worker count follows the cores the process may use (its affinity mask), which the
    // one-core bench row checks here (D-115).
    dredgr_server::log!(Info, "{}: listening on {}, {} indexer(s), zone {}, {workers} worker(s)", version(), values.listen, state.config.with(|c| c.indexers.len()), state.zone.name);
    #[cfg(windows)]
    dredgr_server::service::running();

    // SIGTERM and SIGINT end the process through `exit`, so exit handlers run (the training
    // build of profile-guided optimisation writes its profile there, D-075; the sessions and
    // statuses not yet written are saved and the store closed there, its journal folded into
    // the file) and the exit status is 0 rather than "killed by a signal".
    #[cfg(unix)]
    for kind in [tokio::signal::unix::SignalKind::terminate(), tokio::signal::unix::SignalKind::interrupt()] {
        let mut signal = tokio::signal::unix::signal(kind).map_err(|e| format!("signal handler: {e}"))?;
        let (store, saver) = (store.clone(), Arc::clone(&saver));
        tokio::spawn(async move {
            signal.recv().await;
            dredgr_server::log!(Info, "stopping on signal");
            saver.flush().await;
            store.close().await;
            std::process::exit(0);
        });
    }
    // Windows: Ctrl-C, Ctrl-Break, the console closed, the system shutting down and the service
    // manager's stop, the same way (D-442, D-444); a service then reports it has stopped.
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
        let e = |e: std::io::Error| format!("signal handler: {e}");
        let (mut c, mut b, mut close, mut shutdown) = (ctrl_c().map_err(e)?, ctrl_break().map_err(e)?, ctrl_close().map_err(e)?, ctrl_shutdown().map_err(e)?);
        let (store, saver) = (store.clone(), Arc::clone(&saver));
        tokio::spawn(async move {
            tokio::select! {
                _ = c.recv() => {}
                _ = b.recv() => {}
                _ = close.recv() => {}
                _ = shutdown.recv() => {}
                () = dredgr_server::service::STOP.notified() => {}
            }
            dredgr_server::log!(Info, "stopping on signal");
            saver.flush().await;
            store.close().await;
            dredgr_server::service::stopped(0);
            std::process::exit(0);
        });
    }

    // Compile the configured definitions after the socket is up (D-030), then sweep idle
    // connections. A Torznab indexer's caps are fetched when it is first needed, not at start: a
    // start sends nothing to a site.
    let bg = Arc::clone(&state);
    let refresh = dredgr_server::upstream::run(Arc::clone(&state));
    let history_store = store.clone();
    let sweep = async move {
        let saver = saver;
        // The snapshot as it was at start, dropped after (a later one is the API's to compile).
        for ix in bg.config.load().indexers.values().filter(|ix| !ix.is_generic()) {
            if let Err(e) = ix.ready().await {
                dredgr_server::log!(Warn, "indexer {} ({}): {}", ix.id, ix.name, ix.redact(&e));
            } else if let Ok(r) = ix.ready().await
                && let Some(why) = &r.unsupported
            {
                dredgr_server::log!(Warn, "indexer {} ({}): cannot be searched yet: {why}", ix.id, ix.name);
            }
        }
        // Then, for good: idle upstream connections past their time are closed, not kept until
        // the indexer's next request (D-144 (6)). In this task rather than one of its own: a
        // task type of its own cost 15 KB of binary.
        let mut trim = dredgr_server::alloc::Trim::new(std::time::Instant::now());
        let mut pruned: Option<std::time::Instant> = None;
        let mut backed_up: Option<std::time::Instant> = None;
        loop {
            tokio::time::sleep(dredgr_server::transport::IDLE_SWEEP).await;
            let now = tokio::time::Instant::now();
            for ix in bg.config.load().indexers.values() {
                ix.close_idle(now);
            }
            // After a quiet spell, the memory kept for the next search goes back (D-211).
            if trim.sweep(now.into_std()) {
                history_store.trim();
            }
            // Sessions and statuses whose save the store's full queue refused (D-161, D-169), and
            // the uses counted against the indexers' limits since the last sweep (D-186).
            saver.queue();
            // History older than `historyDays`, once an hour (D-257).
            if pruned.is_none_or(|t| t.elapsed() >= dredgr_server::store::history::PRUNE_EVERY) {
                pruned = Some(std::time::Instant::now());
                let days = bg.system.settings.lock().expect("settings lock").values.history_days;
                dredgr_server::store::history::prune_old(&history_store, days, bg.now_ms().0);
            }
            // Scheduled backups, once an hour (D-283).
            if backed_up.is_none_or(|t| t.elapsed() >= dredgr_server::backup::scheduled::CHECK_EVERY) {
                backed_up = Some(std::time::Instant::now());
                match dredgr_server::backup::scheduled::check(&bg).await {
                    Ok(done) => {
                        if let Some(p) = &done.written {
                            dredgr_server::log!(Info, "scheduled backup written: {}", p.display());
                        }
                        if !done.removed.is_empty() {
                            dredgr_server::log!(Info, "scheduled backups past their retention removed: {}", done.removed.join(", "));
                        }
                    }
                    Err(e) => dredgr_server::log!(Error, "scheduled backup: {e}; tried again within the hour"),
                }
            }
            // The apps' schedule and the syncs they missed in back-off (D-182).
            dredgr_server::sync::run::tick(&bg);
            // A definition file changed since its indexers compiled it (a custom one edited;
            // a refresh's own changes are taken at once): taken now (D-231). A stat a definition
            // indexer.
            dredgr_server::upstream::take_changed(&bg).await;
        }
    };
    // The health events the webhooks are sent (D-292), looked at apart from the sweep so that a
    // slow receiver holds up nothing else.
    let hooks = Arc::clone(&state);
    let watch = async move {
        loop {
            tokio::time::sleep(dredgr_server::webhook::EVERY).await;
            dredgr_server::webhook::tick(&hooks).await;
        }
    };
    // The upstream definitions downloaded and refreshed (D-229) beside, in the same task (a task
    // of its own cost ~8 KB of binary).
    // The apps that sync tested once (G-2, D-452), in the same task.
    let first = Arc::clone(&state);
    let apps_tested = async move { dredgr_server::sync::run::test_at_start(&first).await };
    tokio::spawn(async move {
        tokio::join!(sweep, refresh, watch, apps_tested);
    });

    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            () = state.system.restart.notified() => break,
        };
        let (stream, _) = match accepted {
            Ok(s) => s,
            Err(e) => {
                dredgr_server::log!(Warn, "accept: {e}");
                continue;
            }
        };
        tokio::spawn(api::serve_connection(Arc::clone(&state), stream, api::CLIENT_QUIET_LIMIT));
    }
    // A restore is staged: what is pending is stored (into the store it replaces, kept beside)
    // and the store closed, then `main` starts dredgr again.
    drop(listener);
    dredgr_server::log!(Info, "starting again");
    // The event streams end: their clients connect to the process that follows.
    state.system.events().close();
    if let Some(saver) = &state.system.saver {
        saver.flush().await;
    }
    store.close().await;
    Ok(())
}
