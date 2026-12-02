//! dredgr-server: the indexer manager service around `dredgr-engine`.
//!
//! What exists so far is the part the *arr apps talk to: the Torznab feed and caps routes,
//! answered by running definitions through the engine against the sites, with Prowlarr's
//! request spacing, retries, back-off and failure signals ([`torznab`], [`links`], [`tz`]), and
//! Generic Torznab sites passed through ([`indexer`], D-139); the store ([`store`]); and the
//! frame of dredgr's own API under `/dredgr/v1/` ([`native`], [`openapi`], D-163) with the
//! definitions it offers ([`catalogue`], D-164).

pub mod alloc;
pub mod api;
pub mod auth;
#[cfg(test)]
mod api_doc;
pub mod backup;
pub mod catalogue;
pub mod config;
pub mod coverage;
pub mod decode;
pub mod deflate;
pub mod events;
pub mod gui;
pub mod h1;
pub mod history;
pub mod import;
pub mod indexer;
pub mod limits;
pub mod log;
#[cfg(all(target_arch = "x86_64", any(test, target_env = "musl")))]
pub mod mem;
pub mod links;
pub mod metrics;
pub mod os;
pub mod presets;
pub mod proxy;
mod prowlarr_api;
#[cfg(windows)]
pub mod service;
pub mod native;
pub mod settings;
pub mod solver;
pub mod sync;
pub mod openapi;
pub mod torznab;
pub mod tls;
pub mod transport;
pub mod store;
pub mod timer;
pub mod tz;
pub mod upstream;
pub mod webhook;

/// A port that refuses connections: 127.0.0.3's port 1. No test listens there and none is
/// given it (a socket bound to port 0 gets one from the ephemeral range, far above), so it
/// stays refused for the whole run, where a dropped listener's port could be given to another
/// test's listener and answer (D-226). Not a socket bound and never listening: macOS drops a
/// connection to one unanswered instead of refusing it (D-463).
#[cfg(test)]
pub(crate) const REFUSING_PORT: u16 = 1;
