//! Developer tasks for dredgr. Run as `cargo xtask <task>`.

mod baseline;
mod compare;
mod defs;
mod http;
mod login;
mod rig;
mod stats;

fn main() -> std::process::ExitCode {
    let task = std::env::args().nth(1).unwrap_or_default();
    match task.as_str() {
        "baseline" => {
            match std::env::args().nth(2).as_deref() {
                Some("startup") => baseline::startup_only(),
                Some(other) => {
                    eprintln!("unknown baseline mode: {other}");
                    return std::process::ExitCode::from(2);
                }
                None => baseline::run(),
            }
            std::process::ExitCode::SUCCESS
        }
        "bench" => {
            baseline::bench();
            std::process::ExitCode::SUCCESS
        }
        "compare" => {
            if compare::run() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "login" => {
            if login::run() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "defs" => {
            if defs::run(std::env::args().skip(2).collect()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        _ => {
            eprintln!(
                "usage: cargo xtask <task>\n\n\
                 tasks:\n  \
                 baseline   measure the pinned Prowlarr against the mock and append to bench/LOG.md\n  \
                 bench      the same scenarios against Prowlarr and dredgr (JSON definitions), appended to bench/LOG.md\n  \
                 compare    compare dredgr's engine with the pinned Prowlarr on the rig's JSON definitions\n  \
                 login      observe and compare how Prowlarr and dredgr log in, on the rig's login probes\n  \
                 defs       run the strict loader over the upstream definitions and list diagnostics\n\n\
                 Tasks that start a system under test re-run themselves inside the rig's isolated\n\
                 network namespace (rig/ns.sh, rig/in.sh). Build first: cargo build --release"
            );
            if task.is_empty() || task == "help" || task == "--help" { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(2) }
        }
    }
}
