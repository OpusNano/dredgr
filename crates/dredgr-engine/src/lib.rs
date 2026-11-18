//! dredgr-engine: loads and runs Cardigann YAML indexer definitions.
//!
//! The engine is a library with no network code of its own, so it can be embedded in any program.
//! It contains the strict definition loader, the template evaluator, the .NET regex layer, the
//! filters, the date parsers, the JSON reader and selectors, the HTML document and CSS selectors,
//! the category tables, the search flow for JSON definitions ([`search`]) and the login it runs
//! when a site turns a search away ([`login`]). HTML and XML searches follow.
//!
//! ```
//! let loaded = dredgr_engine::definition::load("id: x\n");
//! assert!(loaded.has_errors()); // required keys are missing, and the loader says which
//! ```

pub mod categories;
pub mod css;
pub mod date;
pub mod definition;
pub mod encoding;
mod encoding_tables;
pub mod filter;
pub mod html;
pub mod json;
pub mod login;
pub mod newznab;
pub mod regex;
pub mod release;
pub mod search;
pub mod sha1;
pub mod template;
pub mod term;
pub mod yaml;
