//! `dredgr`: the indexer manager service; its command line in `dredgr_server::cli`.

/// The static build's allocator: musl's own takes a lock on every call and unmaps freed blocks,
/// which are then faulted in again. Its arenas are committed as used, not
/// ahead (`MI_DEFAULT_ARENA_EAGER_COMMIT`, `.cargo/config.toml`). glibc's: `alloc::tune`.
#[cfg(target_env = "musl")]
#[global_allocator]
static MIMALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    dredgr_server::cli::main();
}
