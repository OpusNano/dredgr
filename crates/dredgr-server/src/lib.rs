//! dredgr-server: the indexer manager service around `dredgr-engine`: the Torznab feed and caps
//! routes the *arr apps talk to, answered by running definitions through the engine against the
//! sites, with Prowlarr's request spacing, retries, back-off and failure signals ([`torznab`],
//! [`links`], [`tz`]), and Generic Torznab sites passed through ([`indexer`]); the store
//! ([`store`]); and dredgr's own API under `/dredgr/v1/` ([`native`], [`openapi`]) with the
//! definitions it offers ([`catalogue`]).

pub mod alloc;
pub mod api;
#[cfg(test)]
mod api_doc;
pub mod auth;
pub mod backup;
pub mod catalogue;
pub mod cli;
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
pub mod links;
pub mod log;
#[cfg(all(target_arch = "x86_64", any(test, target_env = "musl")))]
pub mod mem;
pub mod metrics;
pub mod native;
pub mod openapi;
pub mod os;
pub mod presets;
pub mod prowlarr_api;
pub mod proxy;
#[cfg(windows)]
pub mod service;
pub mod settings;
pub mod solver;
pub mod store;
pub mod sync;
#[doc(hidden)]
pub mod testkit;
pub mod timer;
pub mod tls;
pub mod torznab;
pub mod transport;
pub mod tz;
pub mod upstream;
pub mod webhook;

/// A port that refuses connections: 127.0.0.3's port 1. No test listens there and none is
/// given it (a socket bound to port 0 gets one from the ephemeral range, far above), so it
/// stays refused for the whole run, where a dropped listener's port could be given to another
/// test's listener and answer. Not a socket bound and never listening: macOS drops a
/// connection to one unanswered instead of refusing it.
#[cfg(test)]
pub(crate) const REFUSING_PORT: u16 = 1;
