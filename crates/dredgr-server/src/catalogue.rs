//! The definitions the API offers: every `.yml` file in the definition folders
//! (the custom folder in the data directory first, then the configured ones), each read as far as
//! the API needs it: name, description, links and the settings a user fills in.
//!
//! Nothing here runs at start or on the search path: the folders are
//! read when the API first asks, on a blocking thread, and what was read is kept per file with
//! its modification time and size, so a later listing reads again only the files that changed
//! (an unchanged one costs a stat). The engine's loader reads each file whole, with every check
//! it makes before a definition is used: a definition it refuses is not offered.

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
    /// How far this file is verified against Prowlarr.
    pub verification: crate::coverage::Verification,
}

impl Summary {
    /// Whether a setting's value is a secret: written, never shown, and redacted
    /// from logs. Only checkbox and select values are not (they are the definition's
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
            .map(|(name, kind, label)| definition::Setting {
                name: name.into(),
                kind: kind.into(),
                label: Some(label.into()),
                ..Default::default()
            })
            .collect(),
    }
}

/// What became of one file of the definition folders ([`Catalogue::files`]).
#[derive(Debug, Clone)]
pub enum FileState {
    /// Read and offered under its id.
    Offered(Arc<Summary>),
    /// The loader refuses it, and why; its id is not offered (not from a later folder either).
    Refused(String),
    /// An earlier folder holds a file of the same id (that file's path): this one is not read.
    Hidden(PathBuf),
    /// Its folder names it in [`DROPPED`]: the source it was downloaded from holds it no more.
    /// Not offered, and it claims no id (a later folder's file of the same id is
    /// offered); kept only for the indexers that use it, which still read it by its path.
    Dropped,
}

/// The file of a definition folder naming, one a line, the files the folder holds but no longer
/// offers (`crate::upstream` writes it). A name the catalogue never reads as a definition.
pub const DROPPED: &str = ".dropped";

/// The file names `dir`'s [`DROPPED`] lists; none when it has none.
pub fn dropped_in(dir: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(dir.join(DROPPED))
        .map(|t| t.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// One `.yml` file of the definition folders.
#[derive(Debug, Clone)]
pub struct File {
    pub id: String,
    pub path: PathBuf,
    pub state: FileState,
}

/// One file as last read: refused definitions keep why, so they are not loaded again unchanged.
struct Cached {
    modified: Option<SystemTime>,
    len: u64,
    read: Result<Arc<Summary>, String>,
}

pub struct Catalogue {
    /// The folders in order; the sources' change with the setting ([`Catalogue::set_sources`]).
    dirs: std::sync::RwLock<Vec<PathBuf>>,
    /// Per file path. Held while a listing reads, so two first listings do not both read.
    files: Mutex<HashMap<PathBuf, Cached>>,
}

impl Catalogue {
    pub fn new(dirs: Vec<PathBuf>) -> Catalogue {
        Catalogue { dirs: std::sync::RwLock::new(dirs), files: Mutex::new(HashMap::new()) }
    }

    pub fn dirs(&self) -> Vec<PathBuf> {
        self.dirs.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Read `sources` (the downloaded definitions' folders, in order) in place of the folders in
    /// `<data_dir>/definitions` it read: after `definitions/custom`, before the config file's.
    pub fn set_sources(&self, data_dir: &Path, sources: Vec<PathBuf>) {
        let custom = crate::config::custom_dir(data_dir);
        let root = crate::upstream::root(data_dir);
        let mut dirs = self.dirs.write().unwrap_or_else(|e| e.into_inner());
        let (front, rest): (Vec<PathBuf>, Vec<PathBuf>) =
            dirs.drain(..).filter(|d| d.parent() != Some(root.as_path()) || *d == custom).partition(|d| *d == custom);
        *dirs = front.into_iter().chain(sources).chain(rest).collect();
    }

    /// Every definition the folders offer, by id; where two folders hold the same id, the
    /// earlier folder's (not offered when that one is refused). Blocking: run it off the
    /// runtime's workers.
    pub fn list(&self) -> Vec<Arc<Summary>> {
        self.files()
            .into_iter()
            .filter_map(|f| if let FileState::Offered(s) = f.state { Some(s) } else { None })
            .collect()
    }

    /// Every `.yml` file of the folders, by id and then in the folders' order: the one offered
    /// (or refused) for each id, then those it hides. Blocking.
    pub fn files(&self) -> Vec<File> {
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        let mut offered: Vec<(String, PathBuf)> = Vec::new();
        let mut hidden: Vec<(String, PathBuf)> = Vec::new();
        let mut dropped: Vec<(String, PathBuf)> = Vec::new();
        let mut claimed: HashMap<String, usize> = HashMap::new();
        let dirs = self.dirs();
        for dir in &dirs {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            let gone = dropped_in(dir);
            for path in
                entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "yml"))
            {
                let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| gone.contains(n)) {
                    dropped.push((id, path));
                    continue;
                }
                if claimed.contains_key(&id) {
                    hidden.push((id, path));
                } else {
                    claimed.insert(id.clone(), offered.len());
                    offered.push((id, path));
                }
            }
        }
        refresh(&mut files, &offered);
        let in_a_folder = |p: &Path| dirs.iter().any(|d| p.parent() == Some(d.as_path()));
        files.retain(|p, _| offered.iter().any(|(_, o)| o == p) || !in_a_folder(p));
        let mut out: std::collections::BTreeMap<(&str, usize), File> = std::collections::BTreeMap::new();
        for (id, path) in &offered {
            let state = match files.get(path) {
                Some(Cached { read: Ok(s), .. }) => FileState::Offered(Arc::clone(s)),
                Some(Cached { read: Err(why), .. }) => FileState::Refused(why.clone()),
                // Gone between the folder's listing and its reading.
                None => continue,
            };
            out.insert((id, 0), File { id: id.clone(), path: path.clone(), state });
        }
        for (n, (id, path)) in hidden.iter().enumerate() {
            let by = &offered[claimed[id]].1;
            out.insert((id, n + 1), File { id: id.clone(), path: path.clone(), state: FileState::Hidden(by.clone()) });
        }
        for (n, (id, path)) in dropped.iter().enumerate() {
            out.insert(
                (id, hidden.len() + n + 1),
                File { id: id.clone(), path: path.clone(), state: FileState::Dropped },
            );
        }
        out.into_values().collect()
    }

    /// The definition `id` as the folders offer it. Blocking.
    pub fn find(&self, id: &str) -> Option<Arc<Summary>> {
        if !is_plain_file_stem(id) {
            return None;
        }
        let file = format!("{id}.yml");
        let path = self
            .dirs()
            .iter()
            .filter(|d| !dropped_in(d).contains(&file))
            .map(|d| d.join(&file))
            .find(|p| p.is_file())?;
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
    if loaded {
        crate::alloc::trim();
    }
}

/// Whether `id` can only name a file directly in a folder: no path separators, no `..`, no hidden
/// file.
fn is_plain_file_stem(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('.') && !id.contains(['/', '\\', '\0'])
}

fn read(path: &Path, id: &str) -> Result<Summary, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let loaded = definition::load(&text);
    let errors: Vec<String> = loaded
        .diagnostics
        .iter()
        .filter(|d| d.severity == definition::Severity::Error)
        .map(|d| format!("line {} ({}): {}", d.line, d.path, d.message))
        .collect();
    let def = match loaded.definition {
        Some(d) if errors.is_empty() => d,
        _ => return Err(format!("{}: {}", path.display(), errors.join("; "))),
    };
    let settings = settings_of(&def);
    let verification = crate::coverage::of(&dredgr_engine::sha1::sha1(text.as_bytes()));
    Ok(Summary {
        id: id.to_string(),
        path: path.to_path_buf(),
        name: def.name,
        description: def.description,
        language: def.language,
        privacy: def.privacy,
        links: def.links,
        settings,
        verification,
    })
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
        format!(
            "---\nid: {name}\nname: {name} site\ndescription: d\nlanguage: en-US\ntype: private\nencoding: UTF-8\nlinks:\n  - https://{name}.example/\ncaps:\n  categorymappings:\n    - {{id: 1, cat: Movies}}\n  modes:\n    search: [q]\n{settings}search:\n  paths:\n    - path: browse\n  rows:\n    selector: tr\n  fields:\n    title:\n      selector: a\n    download:\n      selector: a\n      attribute: href\n    size:\n      text: 1\n    seeders:\n      text: 1\n"
        )
    }

    /// The rig's definitions all load, each under its file's name, in order; one that is not a
    /// definition is not offered.
    #[test]
    fn lists_a_folder() {
        let c = Catalogue::new(vec![PathBuf::from(RIG)]);
        let all = c.list();
        let files = std::fs::read_dir(RIG)
            .expect("rig")
            .filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yml")))
            .count();
        assert_eq!(all.len(), files, "every rig definition loads");
        assert!(all.windows(2).all(|w| w[0].id < w[1].id));
        let login = c.find("dredgrbenchlogin").expect("login definition");
        assert_eq!(
            (login.name.as_str(), login.privacy, login.links.len()),
            ("dredgr bench login", Some(Privacy::Private), 1)
        );
        assert_eq!(
            login.settings.iter().map(|s| (s.name.as_str(), s.kind.as_str())).collect::<Vec<_>>(),
            [("username", "text"), ("password", "password")]
        );
        assert!(Arc::ptr_eq(&login, all.iter().find(|s| s.id == "dredgrbenchlogin").expect("listed")), "read once");
        for bad in ["", "../defs/dredgrbenchlogin", ".hidden", "a/b", "nothing"] {
            assert!(c.find(bad).is_none(), "{bad:?}");
        }
    }

    /// Upstream's definitions as Prowlarr uses them (`v11`, a `v12` file of the same name in its
    /// place, as the corpus run takes them), then the pinned Jackett's files taken despite
    /// Prowlarr/Indexers' blocklist (`crate::upstream::TAKEN_DESPITE_BLOCKLIST`): each one the
    /// record holds is offered with the record's level, compared with the record's Prowlarr;
    /// nothing else is offered.
    #[test]
    fn upstream_definitions_carry_the_records_level() {
        let vendor = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor"));
        let root = vendor.join("indexers/definitions");
        assert!(root.join("v11").is_dir(), "{}: run rig/fetch.sh", root.display());
        let pins = include_str!("../../../rig/pins.env");
        let jackett_version =
            pins.lines().find_map(|l| l.strip_prefix("JACKETT_VERSION=")).expect("JACKETT_VERSION pinned");
        let jackett = dir("jackett-taken");
        for name in crate::upstream::TAKEN_DESPITE_BLOCKLIST {
            let from = vendor.join(format!("jackett/{jackett_version}/Jackett/Definitions/{name}"));
            std::fs::copy(&from, jackett.join(name))
                .unwrap_or_else(|e| panic!("{}: {e} (run rig/fetch.sh jackett-definitions)", from.display()));
        }
        let record: serde_json::Value =
            serde_json::from_str(include_str!("../../../coverage/definitions.json")).expect("record");
        let c = Catalogue::new(vec![root.join("v12"), root.join("v11"), jackett.clone()]);
        let files = c.files();
        let mut levels = std::collections::BTreeMap::new();
        for d in record["definitions"].as_array().expect("definitions") {
            let id = d["id"].as_str().expect("id");
            let f = files.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("{id} not in the folders"));
            let file = d["file"].as_str().expect("file");
            assert_eq!(
                f.path,
                file.strip_prefix("jackett/").map_or_else(|| root.join(file), |name| jackett.join(name)),
                "{id}"
            );
            match (&f.state, d["level"].as_str().expect("level")) {
                (FileState::Refused(_), "none") => {}
                (FileState::Offered(s), level) => {
                    assert_eq!(format!("L{}", s.verification.level), level, "{id}");
                    assert_eq!(s.verification.compared_with, record["prowlarr"].as_str(), "{id}");
                    *levels.entry(level).or_insert(0) += 1;
                }
                (state, level) => panic!("{id}: {state:?}, recorded {level}"),
            }
        }
        assert_eq!(
            files.iter().filter(|f| matches!(f.state, FileState::Offered(_) | FileState::Refused(_))).count(),
            record["definitions"].as_array().unwrap().len(),
            "a definition the record does not hold"
        );
        let refused: Vec<&str> =
            files.iter().filter(|f| matches!(f.state, FileState::Refused(_))).map(|f| f.id.as_str()).collect();
        // Prowlarr/Indexers' own hqmusic.yml has an `if` without `else` since 2026-12-07
        // (EXPLAINED `if-without-else`); Health reports it.
        assert_eq!(refused, ["hqmusic"], "Health reports any refused: only the one known");
        assert_eq!(levels.values().sum::<usize>(), 585);
        let unchosen: Vec<(String, String)> = files
            .iter()
            .filter_map(|f| if let FileState::Offered(s) = &f.state { Some(s) } else { None })
            .flat_map(|s| s.settings.iter().filter(|d| !d.default_offered()).map(|d| (s.id.clone(), d.name.clone())))
            .collect();
        assert_eq!(
            unchosen,
            [("korsar".to_string(), "sort".to_string()), ("rousi-pro".into(), "type".into())],
            "settings whose default is not among their options: a new one needs a rule, not a silent default"
        );
    }

    /// The first folder wins for a name in both, even when its file is refused; a changed file is read again, a removed one
    /// forgotten, a broken one not offered; no `settings` key means a user name and a password.
    #[test]
    fn folders_in_order_and_changes() {
        let (custom, more) = (dir("custom"), dir("more"));
        std::fs::write(custom.join("same.yml"), def("same", "settings: []\n")).expect("write");
        std::fs::write(
            more.join("same.yml"),
            def("same", "settings:\n  - {name: cookie, type: text, label: Cookie}\n"),
        )
        .expect("write");
        std::fs::write(more.join("plain.yml"), def("plain", "")).expect("write");
        std::fs::write(more.join("broken.yml"), "id: broken\nname: [").expect("write");
        std::fs::write(more.join("notes.txt"), "not a definition").expect("write");
        std::fs::write(custom.join("hidden.yml"), "id: hidden\nname: [").expect("write");
        std::fs::write(more.join("hidden.yml"), def("hidden", "")).expect("write");
        let absent = std::env::temp_dir().join(format!("dredgr-catalogue-{}-absent", std::process::id())).join("x");
        assert!(!absent.parent().expect("parent").exists());
        let c = Catalogue::new(vec![custom.clone(), absent, more.clone()]);
        let all = c.list();
        assert_eq!(all.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["plain", "same"]);
        assert_eq!(all[1].path, custom.join("same.yml"));
        assert!(all[1].settings.is_empty());
        assert_eq!(
            all[0].settings.iter().map(|s| (s.name.as_str(), s.kind.as_str())).collect::<Vec<_>>(),
            [("username", "text"), ("password", "password")]
        );
        assert!(all[0].is_secret("username") && all[0].is_secret("password") && all[0].is_secret("undeclared"));
        assert!(c.find("broken").is_none());
        assert!(c.find("hidden").is_none(), "a refused custom definition is not replaced by a later folder's");
        assert!(c.describe(&more.join("broken.yml")).is_err_and(|e| e.contains("broken.yml")));
        let files: Vec<(String, PathBuf, String)> = c
            .files()
            .into_iter()
            .map(|f| {
                let state = match f.state {
                    FileState::Offered(s) => format!("offered {}", s.path.display()),
                    FileState::Refused(why) => format!("refused {why}"),
                    FileState::Hidden(by) => format!("hidden by {}", by.display()),
                    FileState::Dropped => "dropped".to_string(),
                };
                (f.id, f.path, state)
            })
            .collect();
        let (b, h, p, s) =
            (more.join("broken.yml"), custom.join("hidden.yml"), more.join("plain.yml"), custom.join("same.yml"));
        assert_eq!(
            files.iter().map(|f| (f.0.as_str(), &f.1)).collect::<Vec<_>>(),
            [
                ("broken", &b),
                ("hidden", &h),
                ("hidden", &more.join("hidden.yml")),
                ("plain", &p),
                ("same", &s),
                ("same", &more.join("same.yml"))
            ]
        );
        assert!(files[0].2.starts_with(&format!("refused {}: line ", b.display())), "{}", files[0].2);
        assert!(files[1].2.starts_with("refused "));
        assert_eq!(files[2].2, format!("hidden by {}", h.display()));
        assert_eq!(
            (files[3].2.clone(), files[4].2.clone(), files[5].2.clone()),
            (
                format!("offered {}", p.display()),
                format!("offered {}", s.display()),
                format!("hidden by {}", s.display())
            )
        );
        assert!(
            all.iter().all(|s| s.verification == crate::coverage::of(&[0; 20]) && s.verification.level == 0),
            "a definition the corpus run never saw is at L0"
        );

        std::fs::remove_file(custom.join("same.yml")).expect("remove");
        // Another size, so the change shows even where the clock does not move between writes.
        std::fs::write(
            more.join("plain.yml"),
            def("plain", "settings:\n  - {name: sort, type: select, default: a, options: {a: A, b: B}}\n"),
        )
        .expect("write");
        let all = c.list();
        assert_eq!(all[1].path, more.join("same.yml"), "the later folder's, once the first has none");
        assert_eq!(
            all[0].settings[0].options,
            [("a".to_string(), "A".to_string()), ("b".to_string(), "B".to_string())]
        );
        assert!(!all[0].is_secret("sort"));
        assert!(!c.files.lock().unwrap().contains_key(&custom.join("same.yml")), "a removed file is forgotten");
        let _ = (std::fs::remove_dir_all(&custom), std::fs::remove_dir_all(&more));
    }
}
