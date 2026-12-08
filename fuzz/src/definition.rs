//! dredgr-engine's definition compiler, which reads Cardigann definitions downloaded at runtime:
//! their YAML, templates, CSS and JSON selectors, regexes, filters and date formats. No panic or
//! stack overflow; a refused definition says why, with at least one error. libFuzzer's
//! `-timeout` bounds the time. The whole input, read as UTF-8 with invalid sequences replaced,
//! is the definition.

use dredgr_engine::definition::Severity;
use dredgr_engine::search::CompiledDefinition;

/// Panics when compiling panics, or refuses a definition without an error diagnostic.
pub fn check(input: &[u8]) {
    let text = String::from_utf8_lossy(input);
    if let Err(diagnostics) = CompiledDefinition::compile(&text) {
        assert!(diagnostics.iter().any(|d| d.severity == Severity::Error), "refused without an error: {diagnostics:?}");
    }
}
