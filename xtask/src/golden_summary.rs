//! `cargo xt golden-summary <tracker> [--json]`: what Prowlarr answered for one tracker in the
//! golden recordings (`verify/golden/`), in short: the files that hold it, the recorded steps by
//! kind and status, the items answered, every item field with how many items carry it and a few
//! of its values, and the deliberate differences `verify/EXPLAINED.toml` lists for it.
//!
//! A native tracker's recording is `native/<tracker>.json` (and its stepped-clock cases,
//! `native/<tracker>-clock.json`); a definition's is `corpus/<definition>/search.json` and
//! `caps.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::compare::{Item, feed_items};

/// Examples kept per field, and their length in the terse print.
const EXAMPLES: usize = 3;
const EXAMPLE_CHARS: usize = 40;

pub fn run(args: &[String]) -> bool {
    let as_json = args.iter().any(|a| a == "--json");
    let names: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let [tracker] = names[..] else {
        eprintln!(
            "usage: cargo xt golden-summary <tracker> [--json]   (a native tracker or a definition, as named in verify/golden/)"
        );
        return false;
    };
    let root = crate::rig::root();
    let mut files = Vec::new();
    for golden in golden_dirs(&root) {
        for path in [golden.join(format!("native/{tracker}.json")), golden.join(format!("native/{tracker}-clock.json"))]
        {
            if path.exists() {
                files.push(native(&root, &path));
            }
        }
        let corpus = golden.join("corpus").join(tracker);
        if corpus.join("search.json").exists() || corpus.join("caps.json").exists() {
            files.push(definition(&root, &corpus));
        }
    }
    if files.is_empty() {
        eprintln!(
            "golden-summary: no recording of `{tracker}` in verify/golden/ (native/<tracker>.json or corpus/<definition>/)"
        );
        return false;
    }
    let explained = std::fs::read_to_string(root.join("verify/EXPLAINED.toml")).unwrap_or_default();
    let differences: Vec<Value> = differences(&explained)
        .into_iter()
        .filter(|d| concerns(d, tracker))
        .map(|d| json!({"key": key_of(&d), "what": d.get("what"), "prowlarr": d.get("prowlarr"), "dredgr": d.get("dredgr")}))
        .collect();
    let summary = json!({"tracker": tracker, "files": files, "differences": differences});
    if as_json {
        println!("{}", serde_json::to_string_pretty(&summary).expect("json"));
    } else {
        print!("{}", terse(&summary));
    }
    true
}

fn golden_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root.join("verify/golden"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn read(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

/// Steps or cases by kind: how many, and how many of each status (`error` when none came).
#[derive(Default)]
struct Kinds(BTreeMap<String, BTreeMap<String, u64>>);

impl Kinds {
    fn add(&mut self, kind: &str, status: &Value) {
        let status = match status {
            Value::Null => "error".to_string(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        *self.0.entry(kind.to_string()).or_default().entry(status).or_default() += 1;
    }

    fn to_json(&self) -> Value {
        Value::Object(
            self.0.iter().map(|(k, by)| (k.clone(), json!({"n": by.values().sum::<u64>(), "status": by}))).collect(),
        )
    }
}

/// Every answer's items as key/value text, in the shape `compare::feed_items` gives a feed's.
#[derive(Default)]
struct Items {
    per_answer: Vec<usize>,
    fields: BTreeMap<String, BTreeMap<String, u64>>,
}

impl Items {
    fn answer(&mut self, items: &[Item]) {
        self.per_answer.push(items.len());
        for item in items {
            for (k, v) in item {
                *self.fields.entry(k.clone()).or_default().entry(v.clone()).or_default() += 1;
            }
        }
    }

    fn to_json(&self) -> Value {
        let total: usize = self.per_answer.iter().sum();
        let fields: Vec<Value> = self
            .fields
            .iter()
            .map(|(name, values)| {
                let mut common: Vec<(&String, &u64)> = values.iter().collect();
                common.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
                json!({"name": name, "present": values.values().sum::<u64>(), "distinct": values.len(),
                    "examples": common.iter().take(EXAMPLES).map(|(v, _)| v.as_str()).collect::<Vec<_>>()})
            })
            .collect();
        json!({"total": total, "answers": self.per_answer.len(), "answers_with_items": self.per_answer.iter().filter(|&&n| n > 0).count(),
            "most_in_one": self.per_answer.iter().max().copied().unwrap_or(0), "fields": fields})
    }
}

/// A native recording's item, as its text values (the recording writes them as Torznab's text).
fn item_of(v: &Value) -> Item {
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string)))
        .collect()
}

fn native(root: &Path, path: &Path) -> Value {
    let g = read(path);
    let mut kinds = Kinds::default();
    let mut items = Items::default();
    let groups = g["groups"].as_array().map_or(&[][..], Vec::as_slice);
    for group in groups {
        for step in group["steps"].as_array().into_iter().flatten() {
            let kind = step["step"].as_str().unwrap_or("?");
            if kind == "site" {
                continue;
            }
            kinds.add(kind, &step["status"]);
            if let Some(list) = step["items"].as_array() {
                items.answer(&list.iter().map(item_of).collect::<Vec<_>>());
            }
        }
    }
    json!({"path": relative(root, path), "kind": "native", "implementation": g["implementation"], "prowlarr": g["prowlarr"], "jackett": g["jackett"],
        "groups": groups.len(), "steps": kinds.to_json(), "items": items.to_json()})
}

fn definition(root: &Path, dir: &Path) -> Value {
    let mut out = json!({"path": relative(root, dir), "kind": "definition"});
    if let Ok(text) = std::fs::read_to_string(dir.join("caps.json")) {
        let caps: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let body = caps["body"].as_str().unwrap_or("");
        out["file"] = caps["file"].clone();
        out["prowlarr"] = caps["prowlarr"].clone();
        out["caps"] = json!({"status": caps["status"], "categories": body.matches("<category ").count(), "subcategories": body.matches("<subcat ").count()});
    }
    if dir.join("search.json").exists() {
        let s = read(&dir.join("search.json"));
        let mut kinds = Kinds::default();
        let mut items = Items::default();
        for case in s["cases"].as_array().into_iter().flatten() {
            let kind = if case["case"].as_str().is_some_and(|c| c.starts_with("l3-")) { "l3 case" } else { "case" };
            kinds.add(kind, &case["status"]);
            if let Some(feed) = case["feed"].as_str() {
                items.answer(&feed_items(feed));
            }
        }
        out["file"] = s["file"].clone();
        out["prowlarr"] = s["prowlarr"].clone();
        out["cases_planned"] = s["cases_planned"].clone();
        out["steps"] = kinds.to_json();
        out["items"] = items.to_json();
    }
    out
}

/// `verify/EXPLAINED.toml`'s entries: `[[difference]]` tables of `key = "text"` lines (the only
/// form the file uses), the text's `\"` and `\\` read back.
fn differences(toml: &str) -> Vec<BTreeMap<String, String>> {
    let mut out: Vec<BTreeMap<String, String>> = Vec::new();
    for line in toml.lines() {
        let line = line.trim();
        if line == "[[difference]]" {
            out.push(BTreeMap::new());
            continue;
        }
        let (Some(entry), Some((key, value))) = (out.last_mut(), line.split_once(" = ")) else { continue };
        let Some(quoted) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else { continue };
        let mut text = String::with_capacity(quoted.len());
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some(other) => text.push(other),
                    None => {}
                }
            } else {
                text.push(c);
            }
        }
        entry.insert(key.trim().to_string(), text);
    }
    out
}

/// An entry's name: its `what` up to the colon (`gazellegames-passkey`).
fn key_of(d: &BTreeMap<String, String>) -> String {
    d.get("what").and_then(|w| w.split_once(':')).map_or_else(String::new, |(k, _)| k.to_string())
}

/// Whether an entry is about this tracker: named after it (`<tracker>-…`), or citing its
/// recording (`…/native/<tracker>.json`, `corpus/<tracker>/`).
fn concerns(d: &BTreeMap<String, String>, tracker: &str) -> bool {
    let key = key_of(d);
    key == tracker
        || key.strip_prefix(tracker).is_some_and(|rest| rest.starts_with('-'))
        || d.values().any(|v| {
            v.contains(&format!("native/{tracker}.json"))
                || v.contains(&format!("native/{tracker}-clock.json"))
                || v.contains(&format!("corpus/{tracker}/"))
        })
}

fn short(text: &str) -> String {
    let one_line = text.replace('\n', "\\n");
    if one_line.chars().count() <= EXAMPLE_CHARS {
        return format!("{one_line:?}");
    }
    let cut: String = one_line.chars().take(EXAMPLE_CHARS - 1).collect();
    format!("{:?}", format!("{cut}…"))
}

/// The summary as a few lines per file.
fn terse(s: &Value) -> String {
    let mut out = String::new();
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    for f in s["files"].as_array().into_iter().flatten() {
        let what = match f["kind"].as_str() {
            Some("native") if f["jackett"].is_string() => format!("native, {} groups", n(&f["groups"])),
            Some("native") => {
                format!("native {}, {} groups", f["implementation"].as_str().unwrap_or("?"), n(&f["groups"]))
            }
            _ => format!("definition {}", f["file"].as_str().unwrap_or("?")),
        };
        let reference = f["jackett"]
            .as_str()
            .map_or_else(|| format!("Prowlarr {}", f["prowlarr"].as_str().unwrap_or("?")), |j| format!("Jackett {j}"));
        out += &format!("{} ({what}; {reference})\n", f["path"].as_str().unwrap_or(""));
        if let Some(caps) = f.get("caps") {
            out += &format!(
                "  caps: status {}, {} categories, {} subcategories\n",
                caps["status"],
                n(&caps["categories"]),
                n(&caps["subcategories"])
            );
        }
        if let Some(steps) = f["steps"].as_object() {
            let list: Vec<String> = steps
                .iter()
                .map(|(k, v)| {
                    let by: Vec<String> =
                        v["status"].as_object().into_iter().flatten().map(|(st, c)| format!("{st}×{c}")).collect();
                    format!("{k} {} ({})", n(&v["n"]), by.join(" "))
                })
                .collect();
            let planned = f["cases_planned"].as_u64().map(|p| format!(", {p} planned")).unwrap_or_default();
            out += &format!("  steps: {}{planned}\n", list.join(", "));
        }
        let items = &f["items"];
        if items.is_object() {
            out += &format!(
                "  items: {} in {} answers ({} with items, at most {} in one)\n",
                n(&items["total"]),
                n(&items["answers"]),
                n(&items["answers_with_items"]),
                n(&items["most_in_one"])
            );
            let fields = items["fields"].as_array().map_or(&[][..], Vec::as_slice);
            let width = fields.iter().filter_map(|x| x["name"].as_str()).map(str::len).max().unwrap_or(0);
            for x in fields {
                let examples: Vec<String> =
                    x["examples"].as_array().into_iter().flatten().filter_map(Value::as_str).map(short).collect();
                out += &format!(
                    "    {:<width$} {:>6} {:>6}  {}\n",
                    x["name"].as_str().unwrap_or(""),
                    n(&x["present"]),
                    format!("{}v", n(&x["distinct"])),
                    examples.join(" ")
                );
            }
        }
    }
    let diffs = s["differences"].as_array().map_or(&[][..], Vec::as_slice);
    out += &format!("deliberate differences (verify/EXPLAINED.toml): {}\n", diffs.len());
    for d in diffs {
        let dredgr: String = d["dredgr"].as_str().unwrap_or("").chars().take(100).collect();
        out += &format!("  {}: dredgr {dredgr}\n", d["key"].as_str().unwrap_or(""));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explained_entries_read_and_matched() {
        let toml = "# head\n\n[[difference]]\nwhat = \"myanonamouse-json-type: a \\\"quoted\\\" answer\"\ndredgr = \"reads it\"\n\n[[difference]]\nwhat = \"rows-left-out: rows\"\nprowlarr = \"x (verify/golden/.../native/torrentday.json: `a`)\"\n\n[[difference]]\nwhat = \"myanonamousey-x: other\"\n";
        let d = differences(toml);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0]["what"], "myanonamouse-json-type: a \"quoted\" answer");
        assert_eq!(key_of(&d[0]), "myanonamouse-json-type");
        assert!(
            concerns(&d[0], "myanonamouse") && !concerns(&d[2], "myanonamouse"),
            "a longer name is another tracker"
        );
        assert!(concerns(&d[1], "torrentday") && !concerns(&d[1], "torrent"));
    }

    #[test]
    fn fields_counted_with_their_commonest_values() {
        let mut items = Items::default();
        let item = |t: &str, s: &str| -> Item {
            [("title".to_string(), t.to_string()), ("attr:seeders".to_string(), s.to_string())].into_iter().collect()
        };
        items.answer(&[item("A", "1"), item("B", "1"), item("C", "2")]);
        items.answer(&[]);
        let mut only_title = Item::new();
        only_title.insert("title".into(), "A".into());
        items.answer(&[only_title]);
        let j = items.to_json();
        assert_eq!(
            (j["total"].as_u64(), j["answers"].as_u64(), j["answers_with_items"].as_u64(), j["most_in_one"].as_u64()),
            (Some(4), Some(3), Some(2), Some(3))
        );
        assert_eq!(
            j["fields"][0],
            json!({"name": "attr:seeders", "present": 3, "distinct": 2, "examples": ["1", "2"]})
        );
        assert_eq!(j["fields"][1], json!({"name": "title", "present": 4, "distinct": 3, "examples": ["A", "B", "C"]}));
        assert_eq!(short(&"x".repeat(50)), format!("\"{}…\"", "x".repeat(39)));
    }
}
