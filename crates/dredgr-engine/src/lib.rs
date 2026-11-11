//! dredgr-engine: loads and runs Cardigann YAML indexer definitions.
//!
//! The engine is a library with no network code of its own, so it can be embedded in any program.
//! Today it contains the strict definition loader; compiling and executing definitions follow.
//!
//! ```
//! let loaded = dredgr_engine::definition::load("id: x\n");
//! assert!(loaded.has_errors()); // required keys are missing, and the loader says which
//! ```

pub mod definition;
pub mod yaml;
