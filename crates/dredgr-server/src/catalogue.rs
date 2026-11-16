//! The definitions the API offers (API-b, D-164): every `.yml` file in the definition folders
//! (the custom folder in the data directory first, then the configured ones), each read as far as
//! the API needs it: name, description, links and the settings a user fills in.
//!
//! Nothing here runs at start or on the search path (DESIGN 2, "Startup rule"): the folders are
//! read when the API first asks, on a blocking thread, and what was read is kept per file with
//! its modification time and size, so a later listing reads again only the files that changed
//! (581 upstream definitions take ~385 ms to load on one core, a listing of unchanged ones a stat
//! per file). The engine's loader reads each file whole, with every check it makes before a
//! definition is used: a definition it refuses is not offered.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use dredgr_engine::definition::{self, Privacy};

/// A definition as the API describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The definition's name for indexers and the API: its file's name without `.yml` (as
    /// Prowlarr names a definition; five upstream files carry another `id` inside).
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub description: String,
    pub language: String,
    pub privacy: Option<Privacy>,
    pub links: Vec<String>,
    pub settings: Vec<definition::Setting>,
}

impl Summary {
    /// Whether a setting's value is a secret: written, never shown (DESIGN 3.5), and redacted
    /// from logs (D-160 (3)). Only checkbox and select values are not (they are the definition's
    /// own option keys); a name the definition does not declare is.
    pub fn is_secret(&self, name: &str) -> bool {
        is_secret(&self.settings, name)
    }
}

/// Whether the value of setting `name` is a secret among `declared` settings: every value but a
/// checkbox's or a select's, a name not declared included.
pub fn is_secret(declared: &[definition::Setting], name: &str) -> bool {
    !declared.iter().any(|s| s.name == name && matches!(s.kind.as_str(), "checkbox" | "select" | "multi-select"))
}

/// The settings a definition asks for: its own, or, when it has no `settings` key at all, a user
/// name and a password (as the engine reads it, `search::Config::new`).
pub fn settings_of(def: &definition::Definition) -> Vec<definition::Setting> {
    match &def.settings {
        Some(s) => s.clone(),
        None => [("username", "text", "Username"), ("password", "password", "Password")]
            .into_iter()
            .map(|(name, kind, label)| definition::Setting { name: name.into(), kind: kind.into(), label: Some(label.into()), ..Default::default() })
            .collect(),
    }
}

/// One file as last read: refused definitions keep why, so they are not loaded again unchanged.
struct Cached {
    modified: Option<SystemTime>,
    len: u64,
    read: Result<Arc<Summary>, String>,
}

pub struct Catalogue {
    dirs: Vec<PathBuf>,
    /// Per file path. Held while a listing reads, so two first listings do not both read.
    files: Mutex<HashMap<PathBuf, Cached>>,
}

impl Catalogue {
    pub fn new(dirs: Vec<PathBuf>) -> Catalogue {
        Catalogue { dirs, files: Mutex::new(HashMap::new()) }
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    /// Every definition the folders offer, by id; where two folders hold the same id, the
    /// earlier folder's (not offered when that one is refused). Blocking: run it off the
    /// runtime's workers.
    pub fn list(&self) -> Vec<Arc<Summary>> {
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        // The files each id is offered from, in the folders' order.
        let mut offered: Vec<(String, PathBuf)> = Vec::new();
        let mut claimed = std::collections::HashSet::new();
        for dir in &self.dirs {
            // A folder that is not there offers nothing (the custom folder usually is not).
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            // In the folder's order: names in one folder differ, so it does not matter.
            for path in entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "yml")) {
                let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                // The first folder holding the name has it, even when its file is refused: a
                // broken custom definition does not fall back silently to another one.
                if claimed.insert(id.clone()) {
                    offered.push((id, path));
                }
            }
        }
        refresh(&mut files, &offered);
        // Files gone from the folders are forgotten, unless an indexer's own path asked for them.
        files.retain(|p, _| offered.iter().any(|(_, o)| o == p) || !self.dirs.iter().any(|d| p.parent() == Some(d.as_path())));
        // By id, in order (no sort of its own: D-164's size).
        let mut out: std::collections::BTreeMap<&str, Arc<Summary>> = std::collections::BTreeMap::new();
        for (id, path) in &offered {
            if let Some(Cached { read: Ok(s), .. }) = files.get(path) {
                out.insert(id, Arc::clone(s));
            }
        }
        out.into_values().collect()
    }

    /// The definition `id` as the folders offer it. Blocking.
    pub fn find(&self, id: &str) -> Option<Arc<Summary>> {
        // Not a name a folder could hold: no path separators, no `..`, no hidden files.
        if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\', '\0']) {
            return None;
        }
        let path = self.dirs.iter().map(|d| d.join(format!("{id}.yml"))).find(|p| p.is_file())?;
        self.describe(&path).ok()
    }

    /// The definition in the file `path`, wherever it is (an indexer of the config file names its
    /// definition by path). Blocking.
    pub fn describe(&self, path: &Path) -> Result<Arc<Summary>, String> {
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        refresh(&mut files, &[(id, path.to_path_buf())]);
        files.get(path).map_or_else(|| Err(format!("{}: cannot be read", path.display())), |c| c.read.clone())
    }
}

/// Read again the files of `wanted` that changed since they were read (or were never read).
fn refresh(files: &mut HashMap<PathBuf, Cached>, wanted: &[(String, PathBuf)]) {
    let mut loaded = false;
    for (id, path) in wanted {
        let Ok(meta) = std::fs::metadata(path) else {
            files.remove(path);
            continue;
        };
        let (modified, len) = (meta.modified().ok(), meta.len());
        if files.get(path).is_some_and(|c| c.modified.is_some() && c.modified == modified && c.len == len) {
            continue;
        }
        let read = read(path, id).map(Arc::new);
        files.insert(path.clone(), Cached { modified, len, read });
        loaded = true;
    }
    // Reading a definition allocates far more than its summary keeps (the whole definition, its
    // regexes). Measured after a first listing of the 581 upstream definitions (D-164): 2.6 MB
    // in use in the whole process, 7.8 MB freed but kept by the allocator (this server keeps
    // freed memory for the next search, D-077); this returns what it can of that.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if loaded {
        // SAFETY: `malloc_trim` only returns free memory to the kernel.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

fn read(path: &Path, id: &str) -> Result<Summary, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let loaded = definition::load(&text);
    let errors: Vec<String> = loaded.diagnostics.iter().filter(|d| d.severity == definition::Severity::Error).map(|d| format!("line {} ({}): {}", d.line, d.path, d.message)).collect();
    let def = match loaded.definition {
        Some(d) if errors.is_empty() => d,
        _ => return Err(format!("{}: {}", path.display(), errors.join("; "))),
    };
    let settings = settings_of(&def);
    Ok(Summary { id: id.to_string(), path: path.to_path_buf(), name: def.name, description: def.description, language: def.language, privacy: def.privacy, links: def.links, settings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-catalogue-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    const RIG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

    fn def(name: &str, settings: &str) -> String {
        format!("---\nid: {name}\nname: {name} site\ndescription: d\nlanguage: en-US\ntype: private\nencoding: UTF-8\nlinks:\n  - https://{name}.example/\ncaps:\n  categorymappings:\n    - {{id: 1, cat: Movies}}\n  modes:\n    search: [q]\n{settings}search:\n  paths:\n    - path: browse\n  rows:\n    selector: tr\n  fields:\n    title:\n      selector: a\n    download:\n      selector: a\n      attribute: href\n    size:\n      text: 1\n    seeders:\n      text: 1\n")
    }

    /// The rig's definitions all load, each under its file's name, in order; one that is not a
    /// definition is not offered.
    #[test]
    fn lists_a_folder() {
        let c = Catalogue::new(vec![PathBuf::from(RIG)]);
        let all = c.list();
        let files = std::fs::read_dir(RIG).expect("rig").filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yml"))).count();
        assert_eq!(all.len(), files, "every rig definition loads");
        assert!(all.windows(2).all(|w| w[0].id < w[1].id));
        let login = c.find("dredgrbenchlogin").expect("login definition");
        assert_eq!((login.name.as_str(), login.privacy, login.links.len()), ("dredgr bench login", Some(Privacy::Private), 1));
        assert_eq!(login.settings.iter().map(|s| (s.name.as_str(), s.kind.as_str())).collect::<Vec<_>>(), [("username", "text"), ("password", "password")]);
        assert!(Arc::ptr_eq(&login, all.iter().find(|s| s.id == "dredgrbenchlogin").expect("listed")), "read once");
        for bad in ["", "../defs/dredgrbenchlogin", ".hidden", "a/b", "nothing"] {
            assert!(c.find(bad).is_none(), "{bad:?}");
        }
    }

    /// The first folder wins for a name in both, even when its file is refused; a changed file is read again, a removed one
    /// forgotten, a broken one not offered; no `settings` key means a user name and a password.
    #[test]
    fn folders_in_order_and_changes() {
        let (custom, more) = (dir("custom"), dir("more"));
        std::fs::write(custom.join("same.yml"), def("same", "settings: []\n")).expect("write");
        std::fs::write(more.join("same.yml"), def("same", "settings:\n  - {name: cookie, type: text, label: Cookie}\n")).expect("write");
        std::fs::write(more.join("plain.yml"), def("plain", "")).expect("write");
        std::fs::write(more.join("broken.yml"), "id: broken\nname: [").expect("write");
        std::fs::write(more.join("notes.txt"), "not a definition").expect("write");
        std::fs::write(custom.join("hidden.yml"), "id: hidden\nname: [").expect("write");
        std::fs::write(more.join("hidden.yml"), def("hidden", "")).expect("write");
        let c = Catalogue::new(vec![custom.clone(), dir("absent-is-fine").join("x"), more.clone()]);
        let all = c.list();
        assert_eq!(all.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["plain", "same"]);
        assert_eq!(all[1].path, custom.join("same.yml"));
        assert!(all[1].settings.is_empty());
        assert_eq!(all[0].settings.iter().map(|s| (s.name.as_str(), s.kind.as_str())).collect::<Vec<_>>(), [("username", "text"), ("password", "password")]);
        assert!(all[0].is_secret("username") && all[0].is_secret("password") && all[0].is_secret("undeclared"));
        assert!(c.find("broken").is_none());
        assert!(c.find("hidden").is_none(), "a refused custom definition is not replaced by a later folder's");
        assert!(c.describe(&more.join("broken.yml")).is_err_and(|e| e.contains("broken.yml")));

        std::fs::remove_file(custom.join("same.yml")).expect("remove");
        // Another size, so the change shows even where the clock does not move between writes.
        std::fs::write(more.join("plain.yml"), def("plain", "settings:\n  - {name: sort, type: select, default: a, options: {a: A, b: B}}\n")).expect("write");
        let all = c.list();
        assert_eq!(all[1].path, more.join("same.yml"), "the later folder's, once the first has none");
        assert_eq!(all[0].settings[0].options, [("a".to_string(), "A".to_string()), ("b".to_string(), "B".to_string())]);
        assert!(!all[0].is_secret("sort"));
        assert!(!c.files.lock().unwrap().contains_key(&custom.join("same.yml")), "a removed file is forgotten");
        let _ = (std::fs::remove_dir_all(&custom), std::fs::remove_dir_all(&more));
    }
}
