//! The fuzz targets' bodies, plain functions taking the fuzzer's input: `fuzz_targets/` hands
//! them to libFuzzer, and `crates/dredgr-server/tests/fuzz_regressions.rs` replays the seeds and
//! `regressions/` through them on stable in the normal test run. A body panics when it finds a
//! bug.

pub mod brotli;
pub mod brotli_reference;
pub mod definition;
pub mod html;
pub mod http1;
pub mod import;
pub mod inflate;
pub mod json;
pub mod page;
pub mod xml;
pub mod zip;
