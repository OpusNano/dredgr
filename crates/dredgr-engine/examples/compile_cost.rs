//! Where the definition-loading time goes: YAML and structure only, templates, regexes.
//! `cargo run --release -p dredgr-engine --example compile_cost -- <defs dir>...`

use std::time::Instant;

use dredgr_engine::definition::{Filter, load};
use dredgr_engine::regex::Regex;
use dredgr_engine::template::Template;

fn main() {
    let mut texts = Vec::new();
    for dir in std::env::args().skip(1) {
        for entry in std::fs::read_dir(&dir).expect("dir") {
            let path = entry.expect("entry").path();
            if path.extension().is_some_and(|e| e == "yml") {
                texts.push(std::fs::read_to_string(&path).expect("read"));
            }
        }
    }
    let t = Instant::now();
    let defs: Vec<_> = texts.iter().filter_map(|t| load(t).definition).collect();
    let load_ms = t.elapsed().as_secs_f64() * 1e3;

    let mut templates: Vec<String> = Vec::new();
    let mut patterns = Vec::new();
    for def in &defs {
        let mut filters: Vec<&Filter> = Vec::new();
        for f in &def.search.fields {
            filters.extend(&f.selector.filters);
            if let Some(t) = &f.selector.text {
                templates.push(t.to_string());
            }
        }
        filters.extend(&def.search.keywords_filters);
        for p in &def.search.paths {
            templates.push(p.path.to_string());
        }
        templates.extend(def.search.inputs.iter().map(|(_, v)| v.to_string()));
        for f in filters {
            if matches!(f.name.as_str(), "re_replace" | "regexp") {
                patterns.extend(f.args.first().cloned());
            } else {
                templates.extend(f.args.iter().cloned());
            }
        }
    }
    templates.retain(|t| t.contains("{{"));
    let t = Instant::now();
    let ok_t = templates.iter().filter(|t| Template::compile(t).is_ok()).count();
    let tpl_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let ok_r = patterns.iter().filter(|p| Regex::new(p).is_ok()).count();
    let re_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("load (incl. checks) {load_ms:.0} ms for {} definitions", defs.len());
    println!("templates: {} ({ok_t} ok) in {tpl_ms:.1} ms, {:.1} us each", templates.len(), tpl_ms * 1e3 / templates.len() as f64);
    println!("regexes:   {} ({ok_r} ok) in {re_ms:.1} ms, {:.1} us each", patterns.len(), re_ms * 1e3 / patterns.len() as f64);
}
