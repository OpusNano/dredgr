//! Developer tasks for dredgr. Run as `cargo xtask <task>`.

mod arr;
mod arr_bench;
mod arr_adopt;
mod arr_flare;
mod arr_limits;
mod arr_grabfail;
mod arr_captcha;
mod arr_rss;
mod arr_switch;
mod arr_sync;
mod arr_syncmore;
mod baseline;
mod compare;
mod compare_newznab;
mod compare_ladder;
mod compare_restart;
mod compare_api;
mod compare_backuproutes;
mod compare_barepaths;
mod compare_appdown;
mod compare_backup;
mod compare_imported;
mod compare_arrversion;
mod compare_sync;
mod compare_syncmore;
mod compare_tags;
mod compare_vip;
mod compare_webhook;
mod compare_webhookgrab;
mod compare_upstream;
mod compare_legacy;
mod compare_presets;
mod compare_schema;
mod compare_native;
mod compare_options;
mod compare_limits;
mod compare_redirect;
mod compare_grabfail;
mod compare_flare;
mod compare_proxy;
mod compare_test;
mod corpus;
mod corpus_answers;
mod corpus_grab;
mod corpus_html;
mod corpus_login;
mod corpus_pages;
mod corpus_search;
mod defs;
mod entities;
mod floor;
mod http;
// Single-steps x86_64 code through Linux's ptrace (D-095): built there only, so xtask itself
// builds on the release's arm64 and macOS runners (D-448).
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod lines;
mod login;
#[cfg(test)]
mod login_server;
mod package;
mod pgo;
mod rig;
mod soak;
mod stats;
mod summary;
mod train;

fn main() -> std::process::ExitCode {
    let task = std::env::args().nth(1).unwrap_or_default();
    let sub = std::env::args().nth(2).unwrap_or_default();
    if timed(&task, &sub) && !release_build() {
        let what = format!("{task} {sub}");
        eprintln!(
            "xtask: `{}` times things or feeds a timed run: it runs only as the release build \
             (`cargo xtask {}`, target/release/xtask), not as {} (`cargo xt` is for the rest)",
            what.trim(),
            what.trim(),
            std::env::current_exe().map_or_else(|_| "this build".into(), |p| p.display().to_string())
        );
        return std::process::ExitCode::from(2);
    }
    // Timed measurements keep the soak quiet while they run (D-143).
    let _quiet = (matches!(task.as_str(), "baseline" | "bench" | "ab" | "arr" | "floor" | "floor-ab" | "pgo" | "decode") || (task == "package" && matches!(sub.as_str(), "" | "musl"))).then(rig::hold_quiet);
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
            if baseline::bench(std::env::args().nth(2).as_deref().unwrap_or("")) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(2) }
        }
        "ab" => {
            if baseline::ab(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(2) }
        }
        "arr" => {
            let ok = match std::env::args().nth(2).as_deref() {
                Some("bench") => arr_bench::run(),
                Some("sync") => arr_sync::run(),
                Some("syncmore") => arr_syncmore::run(),
                Some("adopt") => arr_adopt::run(),
                Some("switch") => arr_switch::run(),
                Some("rss") => arr_rss::run(),
                Some("captcha") => arr_captcha::run(),
                Some("limits") => arr_limits::run(),
                Some("flare") => arr_flare::run(),
                Some("grabfail") if std::env::args().nth(3).as_deref() == Some("dredgr") => arr_grabfail::run_dredgr(),
                Some("grabfail") => arr_grabfail::run(),
                _ => arr::run(),
            };
            if ok { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "compare" => {
            let ok = match std::env::args().nth(2).as_deref() {
                Some("newznab") => compare_newznab::run(),
                Some("test") => compare_test::run(),
                Some("options") => compare_options::run(),
                Some("limits") => compare_limits::run(),
                Some("ladder") => compare_ladder::run(),
                Some("restart") => compare_restart::run(),
                Some("tags") => compare_tags::run(),
                Some("api") => compare_api::run(),
                Some("backuproutes") => compare_backuproutes::run(),
                Some("barepaths") => compare_barepaths::run(),
                Some("sync") => compare_sync::run(),
                Some("syncmore") => compare_syncmore::run(),
                Some("arrversion") => compare_arrversion::run(),
                Some("appdown") => compare_appdown::run(),
                Some("backup") => compare_backup::run(),
                Some("imported") => compare_imported::run(),
                Some("redirect") => compare_redirect::run(),
                Some("grabfail") => compare_grabfail::run(),
                Some("proxy") => compare_proxy::run(),
                Some("flare") => compare_flare::run(),
                Some("upstream") => compare_upstream::run(),
                Some("presets") => compare_presets::run(),
                Some("schema") => compare_schema::run(),
                Some("legacy") => compare_legacy::run(),
                Some("native") => compare_native::run(),
                Some("vip") => compare_vip::run(),
                Some("webhook") => compare_webhook::run(),
                Some("webhookgrab") => compare_webhookgrab::run(),
                _ => compare::run(),
            };
            if ok { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "corpus" => {
            if corpus::run() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "login" => {
            if login::run() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "defs" => {
            if defs::run(std::env::args().skip(2).collect()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "floor" => {
            if floor::run(std::env::args().nth(2).and_then(|n| n.parse().ok())) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "decode" => {
            if floor::decode(std::env::args().nth(2).and_then(|n| n.parse().ok())) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "floor-ab" => {
            if floor::ab(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        "lines" => {
            if lines::run(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "pgo" => {
            if pgo::run(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "package" => {
            if package::run(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "soak" => {
            if soak::main(&std::env::args().skip(2).collect::<Vec<_>>()) { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        "entities" => {
            if entities::run() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
        }
        _ => {
            eprintln!(
                "usage: cargo xtask <task>\n\n\
                 tasks:\n  \
                 baseline   measure the pinned Prowlarr against the mock and append to bench/LOG.md\n  \
                 bench      the bench scenarios against dredgr (about 3 min), appended to bench/LOG.md;\n             \
                 `bench b` only the B rows (about 90 s); `bench d6` only the 200-indexer rows (30 s);\n             \
                 `bench d7` only the one-core rows; `bench d5` only the 429 rows; `bench f2` only paging;\n             \
                 `bench c2` only logins (3.5 min, not in the full bench);\n             \
                 `bench b3` only Torznab passthrough (about 65 s, not in the full bench);\n             \
                 `bench tls` only the HTTPS rows (about 3 min, not in the full bench);\n             \
                 `bench prowlarr`,\n             \
                 `bench both`, `bench b3-prowlarr`, `bench c2-prowlarr`, `bench d5-prowlarr`, `bench d6-prowlarr`, `bench d7-prowlarr`, `bench f2-prowlarr` or `bench tls-prowlarr` measures Prowlarr again\n             \
                 (after a pin or rig change)\n  \
                 ab         two dredgr builds side by side, every scenario alternating between them (about 3 min);\n  \
                            `ab A B b` only G1 and the B rows (about 90 s)\n  \
                 arr        real Sonarr and Radarr against dredgr and Prowlarr in the rig: Test and RSS sync;\n  \
                            `arr bench`: row F3, their searches and RSS syncs timed (about 6 min);\n  \
                            `arr sync`: dredgr's app sync step by step against Prowlarr's recorded one (SY-b3)\n  \
                 compare    compare dredgr's engine with the pinned Prowlarr on the rig's JSON definitions;\n             \
                 `compare newznab`: record Prowlarr's Generic Torznab and Newznab on mock sites\n  \
                 corpus     run every upstream definition through Prowlarr and dredgr (caps so far), write coverage\n  \
                 login      observe and compare how Prowlarr and dredgr log in, on the rig's login probes\n  \
                 defs       run the strict loader over the upstream definitions and list diagnostics\n  \
                 entities   regenerate the HTML character reference table from vendor/html5lib-tests\n  \
                 floor      time each stage of one search without server or network; appends L rows to bench/LOG.md\n  \
                 floor-ab   run two saved builds of the floor example in turn and compare their stages\n  \
                 decode     time decoding a compressed bench page (own inflate, CRC, brotli; D-154); appends L rows\n  \
                 lines      the code lines one search runs, by function (`lines html|json`; single-stepped);\n  \
                            `lines html|json rodata`: the read-only data lines it reads, by reader (D-096)\n  \
                 soak       row I1: dredgr for a day under light faulted load in a namespace of its own (D-143):\n  \
                            `soak run` (foreground, SOAK_MINUTES, 45), `soak start` (detached, 1440), `status`, `stop`, `report`\n  \
                 pgo        profile-guided build: instrumented server trained in the rig, then target/pgo/use;\n  \
                            `pgo bench` or `pgo shapes` trains on one set only (default all, D-088)\n  \
                 package    the release package in target/package (D-265): the PGO build from a clean tree,\n  \
                            stripped, its debug file apart, checked and started in the rig; `cargo xt package <binary>`;\n  \
                            `cargo xt package aarch64-unknown-linux-gnu|-musl`: the arm64 release build (D-307);\n  \
                            `cargo xt package armv7-unknown-linux-gnueabihf|-musleabihf`: 32-bit ARM's (D-440)\n\n\
                 Tasks that start a system under test re-run themselves inside the rig's isolated\n\
                 network namespace (rig/ns.sh, rig/in.sh). Build first: cargo build --release"
            );
            if task.is_empty() || task == "help" || task == "--help" { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(2) }
        }
    }
}

/// Tasks whose numbers depend on how this program was built (it is the bench client) or that
/// copy it for a timed run (the soak): the release build only. The rest also run as the faster to
/// build `tool` profile (`cargo xt`, D-170). `pgo train` is run by `pgo` itself.
fn timed(task: &str, sub: &str) -> bool {
    match task {
        "baseline" | "bench" | "ab" | "floor" | "floor-ab" | "decode" => true,
        "pgo" => sub != "train",
        // Without a binary it makes the PGO build (trained in the rig), glibc's or musl's.
        "package" => matches!(sub, "" | "musl"),
        "soak" => matches!(sub, "run" | "start"),
        "arr" => sub == "bench",
        _ => false,
    }
}

/// Whether this program is the release profile's build: cargo puts it in `<target dir>/release/`
/// (`tool` builds go to `tool/`, dev builds to `debug/`).
fn release_build() -> bool {
    std::env::current_exe().is_ok_and(|p| p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "release"))
}

#[cfg(test)]
mod tests {
    /// The tasks that time something or copy this program for a timed run refuse the `tool` and
    /// dev builds; `pgo train` (run by `pgo` itself) and the soak's reading tasks do not.
    #[test]
    fn the_timed_tasks_are_the_ones_refused_outside_the_release_build() {
        let timed = [("baseline", ""), ("baseline", "startup"), ("bench", ""), ("bench", "b"), ("bench", "c2-prowlarr"), ("ab", "x"), ("floor", ""), ("floor-ab", "a"), ("decode", ""), ("pgo", ""), ("pgo", "bench+shapes"), ("pgo", "musl"), ("package", ""), ("package", "musl"), ("soak", "run"), ("soak", "start"), ("arr", "bench")];
        for (task, sub) in timed {
            assert!(super::timed(task, sub), "{task} {sub}");
        }
        let untimed = [("pgo", "train"), ("package", "smoke"), ("package", "target/release/dredgr"), ("soak", "status"), ("soak", "stop"), ("soak", "report"), ("soak", "inner"), ("arr", ""), ("compare", ""), ("compare", "ladder"), ("corpus", ""), ("login", "cap-"), ("defs", ""), ("lines", "html"), ("entities", ""), ("", "")];
        for (task, sub) in untimed {
            assert!(!super::timed(task, sub), "{task} {sub}");
        }
    }
}
