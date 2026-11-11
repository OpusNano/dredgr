//! dredgr-engine: loads and runs Cardigann YAML indexer definitions.
//!
//! The engine is a library with no network code of its own, so it can be embedded in any program.
//! It contains the strict definition loader, the template evaluator, the .NET regex layer, the
//! filters, the date parsers, the JSON reader and selectors, the category tables, and the search
//! flow for JSON definitions ([`search`]). HTML, XML and login follow.
//!
//! ```
//! let loaded = dredgr_engine::definition::load("id: x\n");
//! assert!(loaded.has_errors()); // required keys are missing, and the loader says which
//! ```

pub mod categories;
pub mod date;
pub mod definition;
pub mod filter;
pub mod json;
pub mod regex;
pub mod release;
pub mod search;
pub mod template;
pub mod yaml;
