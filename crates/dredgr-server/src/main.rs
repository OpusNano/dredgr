//! `dredgr`: the indexer manager service.
//!
//! ```text
//! dredgr --config dredgr.json
//! ```
//!
//! Start-up order (`docs/DESIGN.md` 2, "Startup rule"): read the small configuration file, bind
//! the socket, answer. Definitions are compiled in the background afterwards, or on the first
//! request that needs one (D-030).

use std::collections::HashMap;
use std::sync::Arc;

use dredgr_server::api::{self, State};
use dredgr_server::config::ServiceConfig;
use dredgr_server::indexer::Indexer;
use dredgr_server::links::LinkKey;
use dredgr_server::transport::HostQueue;
use dredgr_server::tz::LocalZone;

fn usage() -> ! {
    eprintln!("usage: dredgr --config <file.json>");
    std::process::exit(2);
}

fn main() {
    dredgr_server::alloc::tune();
    let mut args = std::env::args().skip(1);
    let mut config_path = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => config_path = args.next(),
            "--version" => {
                println!("dredgr {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => usage(),
        }
    }
    let Some(config_path) = config_path else { usage() };
    let config = match ServiceConfig::load(std::path::Path::new(&config_path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dredgr: {e}");
            std::process::exit(1);
        }
    };
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build().expect("tokio runtime");
    if let Err(e) = runtime.block_on(serve(config, workers)) {
        eprintln!("dredgr: {e}");
        std::process::exit(1);
    }
}

async fn serve(config: ServiceConfig, workers: usize) -> Result<(), String> {
    let listener = api::listen(config.listen).map_err(|e| format!("cannot listen on {}: {e}", config.listen))?;
    let zone = LocalZone::from_host().unwrap_or_else(|e| {
        eprintln!("dredgr: time zone: {e}; using UTC");
        LocalZone::utc()
    });
    let links = LinkKey::load_or_create(&config.data_dir.join("link.key")).map_err(|e| format!("download-link key: {e}"))?;
    let deadline = config.deadline();
    let validation = config.certificate_validation;
    let indexers: HashMap<u32, Arc<Indexer>> = config.indexers.into_iter().map(|c| (c.id, Arc::new(Indexer::new(c).validating(validation)))).collect();
    let state = Arc::new(State { api_key: config.api_key, url_base: config.url_base, deadline, indexers, hosts: HostQueue::default(), zone, links });
    // The worker count follows the cores the process may use (its affinity mask), which the
    // one-core bench row checks here (D-115).
    eprintln!("dredgr {}: listening on {}, {} indexer(s), zone {}, {workers} worker(s)", env!("CARGO_PKG_VERSION"), config.listen, state.indexers.len(), state.zone.name);

    // SIGTERM and SIGINT end the process through `exit`, so exit handlers run (the training
    // build of profile-guided optimisation writes its profile there, D-075; persistence will
    // flush there) and the exit status is 0 rather than "killed by a signal".
    for kind in [tokio::signal::unix::SignalKind::terminate(), tokio::signal::unix::SignalKind::interrupt()] {
        let mut signal = tokio::signal::unix::signal(kind).map_err(|e| format!("signal handler: {e}"))?;
        tokio::spawn(async move {
            signal.recv().await;
            eprintln!("dredgr: stopping on signal");
            std::process::exit(0);
        });
    }

    // Compile the configured definitions after the socket is up (D-030), then sweep idle
    // connections. A Torznab indexer's caps are fetched when it is first needed, not at start: a
    // start sends nothing to a site.
    let bg = Arc::clone(&state);
    tokio::spawn(async move {
        for ix in bg.indexers.values().filter(|ix| !ix.is_generic()) {
            if let Err(e) = ix.ready().await {
                eprintln!("dredgr: indexer {} ({}): {e}", ix.id, ix.name);
            } else if let Ok(r) = ix.ready().await
                && let Some(why) = &r.unsupported
            {
                eprintln!("dredgr: indexer {} ({}): cannot be searched yet: {why}", ix.id, ix.name);
            }
        }
        // Then, for good: idle upstream connections past their time are closed, not kept until
        // the indexer's next request (D-144 (6)). In this task rather than one of its own: a
        // task type of its own cost 15 KB of binary.
        loop {
            tokio::time::sleep(dredgr_server::transport::IDLE_SWEEP).await;
            let now = tokio::time::Instant::now();
            for ix in bg.indexers.values() {
                ix.close_idle(now);
            }
        }
    });

    loop {
        let (stream, _) = match listener.accept().await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("dredgr: accept: {e}");
                continue;
            }
        };
        tokio::spawn(api::serve_connection(Arc::clone(&state), stream, api::CLIENT_QUIET_LIMIT));
    }
}
