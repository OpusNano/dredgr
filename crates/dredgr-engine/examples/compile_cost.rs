//! Where the definition-loading time goes: YAML and structure only, templates, regexes; then the
//! time to run every corpus regex over field-like values (a title, a size, a date, a 4 kB text).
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
    let compiled: Vec<Regex> = patterns.iter().filter_map(|p| Regex::new(p).ok()).collect();
    let ok_r = compiled.len();
    let re_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("load (incl. checks) {load_ms:.0} ms for {} definitions", defs.len());
    println!("templates: {} ({ok_t} ok) in {tpl_ms:.1} ms, {:.1} us each", templates.len(), tpl_ms * 1e3 / templates.len() as f64);
    println!("regexes:   {} ({ok_r} ok) in {re_ms:.1} ms, {:.1} us each", patterns.len(), re_ms * 1e3 / patterns.len() as f64);

    // Matching: every regex replaces over each value, as `re_replace` does; best of 5 rounds.
    let title = "The.Show.2024.S01E02.Part.Two.1080p.AMZN.WEB-DL.DDP5.1.H.264-GRP [Сериал / 2024]";
    let long: String = (0..40).map(|i| format!("<td class=\"t{i}\">{title} 1.37 GiB 2026-11-12 10:{i:02} seeders {i}</td>\n")).collect();
    let values = ["1.37 GiB", "2026-11-12 10:00", title, long.as_str()];
    let replacements: Vec<_> = compiled.iter().map(|r| dredgr_engine::regex::Replacement::new("$1", r)).collect();
    for value in values {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t = Instant::now();
            for (r, replacement) in compiled.iter().zip(&replacements) {
                let _ = std::hint::black_box(r.replace_all(std::hint::black_box(value), replacement));
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
        }
        println!("match {:>5} bytes: {best:.2} ms for {ok_r} regexes", value.len());
    }
}
