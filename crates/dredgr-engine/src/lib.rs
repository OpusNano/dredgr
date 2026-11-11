//! dredgr-engine: loads and runs Cardigann YAML indexer definitions.
//!
//! The engine is a library with no network code of its own, so it can be embedded in any program.
//! It contains the strict definition loader, the template evaluator, the .NET regex layer, the
//! filters and the date parsers; selectors and the search flow follow.
//!
//! ```
//! let loaded = dredgr_engine::definition::load("id: x\n");
//! assert!(loaded.has_errors()); // required keys are missing, and the loader says which
//! ```

pub mod date;
pub mod definition;
pub mod filter;
pub mod json;
pub mod regex;
pub mod template;
pub mod yaml;
