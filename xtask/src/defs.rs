//! `cargo xtask defs`: run the strict loader over the upstream definitions and report every
//! diagnostic. This is coverage level L0 (structure only, so far) from `docs/VERIFICATION.md`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use dredgr_engine::date::{Clock, DateFormat, Timestamp, UTC};
use dredgr_engine::categories::CategoryMap;
use dredgr_engine::search::CompiledDefinition;
use dredgr_engine::definition::{Definition, DownloadSelector, Filter, ResponseKind, Selector, Severity, load};

use crate::rig;

pub fn run(dirs: Vec<String>) -> bool {
    let dirs: Vec<PathBuf> = if dirs.is_empty() {
        ["v11", "v12"].iter().map(|v| rig::root().join("vendor/indexers/definitions").join(v)).collect()
    } else {
        dirs.into_iter().map(PathBuf::from).collect()
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in &dirs {
        let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e} (run rig/fetch.sh definitions)", dir.display()));
        files.extend(entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "yml")));
    }
    files.sort();

    let (mut clean, mut with_errors, mut with_warnings_only) = (0usize, 0usize, 0usize);
    // message (with the varying parts of the path removed) -> (count, example)
    let mut groups: BTreeMap<(String, String), (usize, String)> = BTreeMap::new();
    let mut bytes = 0usize;
    let mut totals = Totals::default();
    let mut date_formats: BTreeMap<String, usize> = BTreeMap::new();
    // Why the search flow cannot run a definition yet -> count (the first reason only).
    let mut not_runnable: BTreeMap<String, usize> = BTreeMap::new();
    let mut runnable = 0usize;
    let started = Instant::now();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        bytes += text.len();
        let loaded = load(&text);
        if let Some(def) = &loaded.definition {
            totals.add(def);
            for f in all_filters(def) {
                if matches!(f.name.as_str(), "dateparse" | "timeparse")
                    && let Some(format) = f.args.first()
                {
                    *date_formats.entry(format.clone()).or_default() += 1;
                }
            }
        }
        if !loaded.has_errors()
            && let Some(def) = loaded.definition.clone()
        {
            let compiled = CompiledDefinition { categories: CategoryMap::new(&def.caps), definition: def, warnings: Vec::new() };
            match compiled.unsupported() {
                None => runnable += 1,
                Some(why) => *not_runnable.entry(why).or_default() += 1,
            }
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if loaded.diagnostics.is_empty() {
            clean += 1;
        } else if loaded.has_errors() {
            with_errors += 1;
        } else {
            with_warnings_only += 1;
        }
        for d in &loaded.diagnostics {
            let severity = if d.severity == Severity::Error { "error" } else { "warning" };
            let entry = groups.entry((severity.to_string(), format!("{}: {}", generalise(&d.path), d.message))).or_insert((0, String::new()));
            entry.0 += 1;
            if entry.1.is_empty() {
                entry.1 = format!("{name}:{} ({})", d.line, d.path);
            }
        }
    }
    let elapsed = started.elapsed();
    println!(
        "{} definitions, {:.1} MB: {clean} load clean, {with_warnings_only} with warnings only, {with_errors} with errors ({:.0} ms to read and load all)",
        files.len(),
        bytes as f64 / 1e6,
        elapsed.as_secs_f64() * 1000.0
    );
    for ((severity, what), (count, example)) in &groups {
        println!("  {severity:<7} x{count:<4} {what}   e.g. {example}");
    }
    println!("read: {totals:?}");
    println!("search flow: {runnable} definitions runnable now; the others need:");
    let mut reasons: Vec<(&String, &usize)> = not_runnable.iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (why, count) in reasons {
        println!("  x{count:<4} {why}");
    }
    let dates_ok = check_date_formats(&date_formats);
    with_errors == 0 && dates_ok
}

/// Every `dateparse` format in the corpus must read back what it writes, for instants that
/// exercise one- and two-digit fields, both halves of the day and both ends of the year. The text
/// is compared, so formats without a year or a time of day still check what they do contain.
fn check_date_formats(formats: &BTreeMap<String, usize>) -> bool {
    // 2017-09-08 07:05:00, 2024-12-31 23:59:59, 2001-02-28 12:00:00, 2049-07-04 00:30:09 (UTC).
    let instants = [1_504_854_300, 1_735_689_599, 983_361_600, 2_509_057_809].map(Timestamp);
    let mut failures = 0;
    for format in formats.keys() {
        let Ok(f) = DateFormat::new(format) else { continue };
        for t in instants {
            let clock = Clock { now: t, zone: &UTC };
            let text = f.format_utc(t);
            match f.parse(&text, &clock) {
                Ok(back) if f.format_utc(back) == text => {}
                other => {
                    failures += 1;
                    println!("  date    `{format}`: wrote `{text}`, read back {other:?}");
                }
            }
        }
    }
    println!("dates: {} distinct dateparse formats ({} uses), {failures} round-trip failures", formats.len(), formats.values().sum::<usize>());
    failures == 0
}

/// Every filter list in a definition.
fn all_filters(def: &Definition) -> Vec<&Filter> {
    let mut out: Vec<&Filter> = Vec::new();
    let search = &def.search;
    out.extend(search.keywords_filters.iter().chain(&search.preprocessing_filters).chain(&search.rows.filters));
    let mut selectors: Vec<&Selector> = search.fields.iter().map(|f| &f.selector).collect();
    selectors.extend(search.rows.date_headers.iter().chain(&search.rows.count));
    selectors.extend(search.error.iter().filter_map(|e| e.message.as_ref()));
    let mut downloads: Vec<&DownloadSelector> = Vec::new();
    if let Some(login) = &def.login {
        selectors.extend(login.selector_inputs.iter().chain(&login.get_selector_inputs).map(|(_, s)| s));
        selectors.extend(login.error.iter().filter_map(|e| e.message.as_ref()));
    }
    if let Some(download) = &def.download {
        downloads.extend(&download.selectors);
        downloads.extend(download.before.as_ref().and_then(|b| b.path_selector.as_ref()));
        if let Some(infohash) = &download.infohash {
            downloads.extend(infohash.hash.iter().chain(&infohash.title));
        }
    }
    out.extend(selectors.into_iter().flat_map(|s| &s.filters));
    out.extend(downloads.into_iter().flat_map(|s| &s.filters));
    out
}

/// Counts of what the loader actually read, to compare against an independent count of the same
/// corpus (`tools/corpus-stats/analyze_defs.py`). A strict loader that reads nothing would also
/// report no diagnostics; these numbers show it reads everything.
#[derive(Debug, Default)]
struct Totals {
    with_login: usize,
    html: usize,
    json: usize,
    xml: usize,
    search_paths: usize,
    category_mappings: usize,
    settings: usize,
    fields: usize,
    filters: usize,
    download_blocks: usize,
}

impl Totals {
    fn add(&mut self, def: &Definition) {
        let sel = |s: &Selector| s.filters.len();
        let dl = |s: &DownloadSelector| s.filters.len();
        self.with_login += usize::from(def.login.is_some());
        match def.search.paths.first().map(|p| p.response) {
            Some(ResponseKind::Json) => self.json += 1,
            Some(ResponseKind::Xml) => self.xml += 1,
            _ => self.html += 1,
        }
        self.search_paths += def.search.paths.len();
        self.category_mappings += def.caps.category_mappings.len();
        self.settings += def.settings.as_ref().map_or(0, Vec::len);
        self.fields += def.search.fields.len();
        self.download_blocks += usize::from(def.download.is_some());
        let search = &def.search;
        self.filters += search.keywords_filters.len() + search.preprocessing_filters.len() + search.rows.filters.len();
        self.filters += search.rows.date_headers.as_ref().map_or(0, sel) + search.rows.count.as_ref().map_or(0, sel);
        self.filters += search.fields.iter().map(|f| sel(&f.selector)).sum::<usize>();
        self.filters += search.error.iter().filter_map(|e| e.message.as_ref()).map(sel).sum::<usize>();
        if let Some(login) = &def.login {
            self.filters += login.selector_inputs.iter().chain(&login.get_selector_inputs).map(|(_, s)| sel(s)).sum::<usize>();
            self.filters += login.error.iter().filter_map(|e| e.message.as_ref()).map(sel).sum::<usize>();
        }
        if let Some(download) = &def.download {
            self.filters += download.selectors.iter().map(dl).sum::<usize>();
            if let Some(before) = &download.before {
                self.filters += before.path_selector.as_ref().map_or(0, dl);
            }
            if let Some(infohash) = &download.infohash {
                self.filters += infohash.hash.as_ref().map_or(0, dl) + infohash.title.as_ref().map_or(0, dl);
            }
        }
    }
}

/// Replace list indexes and user-chosen names in a path so that like diagnostics group together.
fn generalise(path: &str) -> String {
    let mut out = String::new();
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '[' {
            while chars.peek().is_some_and(|d| d.is_ascii_digit()) {
                chars.next();
            }
            out.push('N');
        }
    }
    out
}
