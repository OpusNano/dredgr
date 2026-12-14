//! What a user or client can reach, as one list in `verify/surface.tsv`: the settings with their
//! flags, variables and config keys, every route of both APIs, each native tracker with its
//! settings and a digest of its caps document, the keys a definition may use, the GUI's screens
//! and a digest of the OpenAPI document (its `info.version` masked, so a release leaves it
//! alone). A test fails when the file differs from what the code gives; `cargo xt surface`
//! rewrites it, and its diff is the change in what dredgr offers.

use std::fmt::Write;

use dredgr_native::{Native, SettingKind, Spec, trackers};
use dredgr_server::settings::Name;

use crate::rig;

const FILE: &str = "verify/surface.tsv";

fn field(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n")
}

fn row(out: &mut String, fields: &[&str]) {
    let line: Vec<String> = fields.iter().map(|f| field(f)).collect();
    writeln!(out, "{}", line.join("\t")).expect("write to a String");
}

fn digest(bytes: &[u8]) -> String {
    dredgr_engine::sha1::sha1(bytes)[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// Settings that make `Native::new` accept the tracker: a text one without a default gets a
/// value of an allowed length.
fn settings_of(spec: &Spec) -> Vec<(String, String)> {
    spec.settings
        .iter()
        .map(|s| {
            let len = spec.lengths.iter().find(|(n, _)| *n == s.name).and_then(|(_, l)| l.first()).copied();
            let value = match (s.default, len) {
                ("", Some(n)) => "a".repeat(n),
                ("", None) if s.name == "cookie" => "a=b".to_string(),
                ("", None) if s.name == "username" => "a@a.a".to_string(),
                ("", None) if matches!(s.kind, SettingKind::Text | SettingKind::Password) => "a".to_string(),
                (d, _) => d.to_string(),
            };
            (s.name.to_string(), value)
        })
        .collect()
}

/// The name of every `take("...")` of the definition loader: the keys it accepts.
fn definition_keys(source: &str) -> Vec<&str> {
    let mut keys: Vec<&str> = source.split("take(\"").skip(1).filter_map(|rest| rest.split('"').next()).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn gui_screens(source: &str) -> Vec<(&str, &str)> {
    source
        .lines()
        .filter_map(|l| {
            let name = l.split_once("{route: \"")?.1.split('"').next()?;
            let op = l.split_once("op: \"").map_or("", |(_, r)| r.split('"').next().unwrap_or(""));
            Some((name, op))
        })
        .collect()
}

pub(crate) fn build() -> String {
    let root = rig::root();
    let read = |path: &str| std::fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut out = String::new();
    row(&mut out, &["usage", dredgr_server::cli::USAGE]);
    for n in Name::ALL {
        row(&mut out, &["setting", n.key(), &n.flag(), &n.env_key(), n.file_key()]);
    }
    for r in dredgr_server::native::ROUTES {
        let op = &r.op;
        let public = if op.public { "public" } else { "key" };
        row(&mut out, &["route", "/dredgr/v1", op.method, op.path, public, &op.status.to_string()]);
    }
    for (method, path) in dredgr_server::prowlarr_api::ROUTES {
        row(&mut out, &["route", "/api", method, path]);
    }
    for spec in trackers() {
        let implementation = spec.implementation;
        let links = spec.links.join(" ");
        row(&mut out, &["tracker", spec.id, spec.name, implementation, spec.language, &links]);
        for s in spec.settings {
            let kind = format!("{:?}", s.kind);
            let required = if s.required { "required" } else { "optional" };
            row(&mut out, &["tracker-setting", spec.id, s.name, &kind, s.label, s.help, s.default, required]);
        }
        let caps = match Native::new(
            spec.id,
            spec.links.first().copied().unwrap_or("https://example.invalid/"),
            &settings_of(spec),
        ) {
            Ok(native) => {
                let mut doc = String::new();
                dredgr_server::torznab::write_torznab_caps(&mut doc, native.caps());
                digest(doc.as_bytes())
            }
            Err(e) => format!("not built: {e}"),
        };
        row(&mut out, &["tracker-caps", spec.id, &caps]);
    }
    let engine = String::from_utf8(read("crates/dredgr-engine/src/definition.rs")).expect("UTF-8");
    for key in definition_keys(&engine) {
        row(&mut out, &["definition-key", key]);
    }
    let gui = String::from_utf8(read("gui/main.js")).expect("UTF-8");
    for (name, op) in gui_screens(&gui) {
        row(&mut out, &["gui-route", name, op]);
    }
    let openapi = String::from_utf8(read("crates/dredgr-server/src/openapi.json")).expect("UTF-8");
    let unversioned =
        openapi.replace(&format!("\"version\": \"{}\"", env!("CARGO_PKG_VERSION")), "\"version\": \"version\"");
    row(&mut out, &["openapi", &digest(unversioned.as_bytes())]);
    out
}

pub fn run() -> bool {
    let path = rig::root().join(FILE);
    match std::fs::write(&path, build()) {
        Ok(()) => {
            eprintln!("surface: written {}", path.display());
            true
        }
        Err(e) => {
            eprintln!("surface: {}: {e}", path.display());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_surface_file_is_what_the_code_gives() {
        let committed = std::fs::read_to_string(rig::root().join(FILE)).unwrap_or_default();
        assert!(
            committed == build(),
            "{FILE} differs from the code: run `cargo xt surface`, review the diff, commit it"
        );
    }

    #[test]
    fn a_field_cannot_break_the_line() {
        assert_eq!(field("a\tb\nc\\"), "a\\tb\\nc\\\\");
    }
}
