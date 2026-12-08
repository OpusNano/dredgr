//! L3 of the corpus run for JSON definitions: a page of rows generated from the
//! definition's own selectors, which Prowlarr and dredgr then both read.
//!
//! The page follows the rows selector's path to an array of rows (each wrapped in an outer object
//! when `rows.attribute` is used, several to one outer object with `multiple`), puts the row count
//! at `rows.count`'s path, and gives every path a field selects a value. Values come from a list
//! of candidates per path, chosen by what the fields reading it are (`case` keys, a `dateparse`
//! layout, a category, a size, a count, a link...), varied from row to row. The page is checked
//! locally first: dredgr's engine must read every row of it. When a field fails, its path moves
//! on to its next candidate and the page is tried again; when the candidates run out, the
//! definition is reported as one the generator cannot satisfy. Which candidate wins says nothing
//! about correctness: Prowlarr's reading of the same page is what the run compares.

use dredgr_engine::categories::CategoryMap;
use dredgr_engine::definition::{Definition, Field};
use dredgr_engine::search::{Config, Outcome, SearchError};
use dredgr_engine::template::{Context, RenderError, Value as TplValue, Var};
use serde_json::{Value, json};

use crate::corpus_search::Page;

/// Rows on a page when no `case` asks for more, and the most there will be.
const MIN_ROWS: usize = 4;
const MAX_ROWS: usize = 8;
/// How many pages the generator tries before it gives up.
const MAX_TRIES: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Member(String),
    Index(usize),
}

/// One path the fields select, and the values it may hold.
#[derive(Debug)]
struct Slot {
    /// Read from the outer object (`..name`), not from the row.
    parent: bool,
    path: Vec<Step>,
    /// The fields that read it.
    fields: Vec<String>,
    /// Every field reading it is optional or has a default: the last row leaves it out.
    optional: bool,
    /// Each candidate holds one value per row.
    candidates: Vec<Vec<Value>>,
    choice: usize,
}

/// The page that came out, and how it was found.
#[derive(Debug)]
pub(crate) struct Generated {
    pub page: Page,
    pub rows: usize,
    /// Rows on the page.
    pub planned: usize,
    /// Pages tried, the accepted one included.
    pub tries: usize,
}

/// A page for a JSON definition, checked with `check` (dredgr's engine on the page; the search
/// must find every row). `site` is the mock site's URL, for absolute links.
pub(crate) fn json_page(
    def: &Definition,
    cats: &CategoryMap,
    config: &Config,
    site: &str,
    check: &mut dyn FnMut(&Page) -> Result<Outcome, SearchError>,
) -> Result<Generated, String> {
    let rows_sel = def.search.rows.selector.as_ref().ok_or("no rows selector")?;
    let rows_sel = rows_sel.text.render(&Settings(config)).map_err(|e| format!("rows selector: {e}"))?;
    let (_, rows_path, rows_contains) = path_of(&rows_sel)?;
    let attribute = match def.search.rows.attribute.as_deref() {
        Some(a) => Some(path_of(a)?.1),
        None => None,
    };
    let multiple = def.search.rows.multiple && attribute.is_some();
    let count = match def.search.rows.count.as_ref().and_then(|c| c.selector.as_deref()) {
        Some(c) => Some(path_of(c)?.1),
        None => None,
    };
    let case_rows = def.search.fields.iter().map(|f| f.selector.case().len() + 1).max().unwrap_or(0);
    let n = case_rows.clamp(MIN_ROWS, MAX_ROWS);
    let mut slots = slots(def, cats, site, n, &rows_contains)?;
    let mut last_row_omits_optional = n >= 2;

    let mut last = String::new();
    for tries in 1..=MAX_TRIES {
        let page = Page {
            content_type: "application/json; charset=utf-8".into(),
            body: build(
                &rows_path,
                attribute.as_deref(),
                multiple,
                count.as_deref(),
                &slots,
                n,
                last_row_omits_optional,
            )
            .into_bytes(),
        };
        let failed_field = match check(&page) {
            Ok(o) if o.releases.len() == n => return Ok(Generated { page, rows: n, planned: n, tries }),
            Ok(o) => {
                let some_rows_pass_the_filters = !o.releases.is_empty();
                if some_rows_pass_the_filters {
                    return Ok(Generated { page, rows: o.releases.len(), planned: n, tries });
                }
                last = "no release came out".into();
                None
            }
            Err(SearchError::Row(why)) => {
                if last_row_omits_optional && why.starts_with(&format!("row {}: ", n - 1)) {
                    last_row_omits_optional = false;
                    last = why;
                    continue;
                }
                last = why.clone();
                field_of(&why)
            }
            Err(e) => return Err(format!("dredgr's search on the generated page failed: {e}")),
        };
        let advanced = match failed_field.as_deref() {
            Some("no title") => advance(&mut slots, |s| s.fields.iter().any(|f| role(f, "").0 == Role::Title)),
            Some(field) => {
                let reads = reads_of(def, field);
                advance(&mut slots, |s| s.fields.iter().any(|f| f == field || reads.contains(f)))
            }
            None => false,
        };
        if !advanced {
            return Err(format!("no candidate left: {last}"));
        }
    }
    Err(format!("gave up after {MAX_TRIES} pages: {last}"))
}

/// The fields whose `.Result` the texts of field `name` read (its template, default, `case`
/// values and filter arguments).
pub(crate) fn reads_of(def: &Definition, name: &str) -> Vec<String> {
    let mut texts: Vec<&str> = Vec::new();
    for f in def.search.fields.iter().filter(|f| f.name == name) {
        let sel = &f.selector;
        texts.extend(sel.text.as_ref().map(|t| t.as_str()));
        texts.extend(sel.default().map(|t| t.as_str()));
        texts.extend(sel.case().iter().map(|(_, v)| v.as_str()));
        texts.extend(sel.filters.iter().flat_map(|fl| fl.args.iter().map(String::as_str)));
    }
    let mut out = Vec::new();
    for t in texts {
        for (i, _) in t.match_indices(".Result.") {
            let rest = &t[i + 8..];
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            out.push(rest[..end].to_string());
        }
    }
    out
}

/// Moves every matching slot to its next candidate; false when none could move.
fn advance(slots: &mut [Slot], pick: impl Fn(&Slot) -> bool) -> bool {
    let mut moved = false;
    for s in slots.iter_mut().filter(|s| pick(s)) {
        if s.choice + 1 < s.candidates.len() {
            s.choice += 1;
            moved = true;
        }
    }
    moved
}

/// [`advance`] over slots of another kind: each given as (its fields, its number of
/// candidates, its choice).
pub(crate) fn advance_by<'a>(
    slots: impl Iterator<Item = (&'a Vec<String>, usize, &'a mut usize)>,
    pick: impl Fn(&[String]) -> bool,
) -> bool {
    let mut moved = false;
    for (fields, len, choice) in slots {
        if pick(fields) && *choice + 1 < len {
            *choice += 1;
            moved = true;
        }
    }
    moved
}

/// The field a row error names (`row 0: field date: ...`), or `no title`.
pub(crate) fn field_of(why: &str) -> Option<String> {
    let rest = why.split_once(": ").map_or(why, |(_, r)| r);
    if let Some(f) = rest.strip_prefix("field ") {
        return f.split(':').next().map(str::to_string);
    }
    if rest.starts_with("no title") {
        return Some("no title".into());
    }
    None
}

/// What a selector's pseudo-classes ask of the value: the text every `:contains(...)` outside a
/// `:not(...)` needs, at the path below the selected node that its `:has(...)` names (empty for
/// the node itself).
type Contains = Vec<(Vec<Step>, String)>;

/// A selector's path: whether it starts at the parent, its steps, and what its pseudo-classes
/// ask for. Template actions are left out (callers render templated selectors first).
fn path_of(selector: &str) -> Result<(bool, Vec<Step>, Contains), String> {
    let mut plain = String::new();
    let mut rest = selector;
    while let Some(i) = rest.find("{{") {
        plain.push_str(&rest[..i]);
        rest = rest[i..].find("}}").map_or("", |j| &rest[i + j + 2..]);
    }
    plain.push_str(rest);
    let (path, pseudos) = match plain.find(':') {
        Some(i) => (&plain[..i], &plain[i..]),
        None => (plain.as_str(), ""),
    };
    let mut path = path.trim();
    let parent = path.starts_with("..");
    if parent {
        path = &path[2..];
    }
    let steps = steps_of(path, selector)?;
    let mut open: Vec<Option<Vec<Step>>> = Vec::new();
    let mut contains = Vec::new();
    let mut i = 0;
    while i < pseudos.len() {
        let r = &pseudos[i..];
        if r.starts_with(":not(") {
            open.push(None);
            i += 5;
        } else if let Some(inner) = r.strip_prefix(":has(") {
            let len = inner.find([':', ')']).unwrap_or(inner.len());
            open.push(Some(steps_of(&inner[..len], selector)?));
            i += 5 + len;
        } else if let Some(t) = r.strip_prefix(":contains(") {
            let end = t.find(')').unwrap_or(t.len());
            if open.iter().all(Option::is_some) {
                let raw = &t[..end];
                let text = ['"', '\'']
                    .iter()
                    .find_map(|q| raw.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)))
                    .unwrap_or(raw);
                let at: Vec<Step> = open.iter().flatten().flatten().cloned().collect();
                contains.push((at, text.to_string()));
            }
            i += 10 + end + 1;
        } else if r.starts_with(')') {
            open.pop();
            i += 1;
        } else {
            i += r.chars().next().map_or(1, char::len_utf8);
        }
    }
    Ok((parent, steps, contains))
}

/// The steps of a plain path (`$`, `a.b`, `files[0].name`).
fn steps_of(path: &str, selector: &str) -> Result<Vec<Step>, String> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path).trim_start_matches('.');
    let mut steps = Vec::new();
    for part in path.split('.').filter(|p| !p.is_empty()) {
        let (name, mut idx) = part.split_once('[').map_or((part, ""), |(n, r)| (n, r));
        if !name.is_empty() {
            steps.push(Step::Member(name.to_string()));
        }
        while !idx.is_empty() {
            let (i, r) = idx.split_once(']').ok_or_else(|| format!("`{selector}`: `[` without `]`"))?;
            steps.push(Step::Index(i.parse().map_err(|_| format!("`{selector}`: index `{i}`"))?));
            idx = r.strip_prefix('[').unwrap_or("");
        }
    }
    Ok(steps)
}

/// A templated selector rendered with the indexer's settings (`.Config.<name>`); the rows
/// selectors of the corpus read nothing else.
pub(crate) struct Settings<'a>(pub &'a Config);

impl Context for Settings<'_> {
    fn var(&self, var: &Var) -> Result<TplValue<'_>, RenderError> {
        Ok(match var {
            Var::Config(name) => self.0.get(name),
            Var::True => TplValue::Str("True".into()),
            _ => TplValue::Null,
        })
    }
}

/// The slots of a definition: one per distinct path its selector fields read (a field with
/// `text` reads no path), with their candidates. `rows_contains` is what the rows selector asks
/// of each row; a path it names that no field reads gets a slot of its own.
fn slots(
    def: &Definition,
    cats: &CategoryMap,
    site: &str,
    n: usize,
    rows_contains: &Contains,
) -> Result<Vec<Slot>, String> {
    let mut slots: Vec<Slot> = Vec::new();
    let mut readers: Vec<Vec<&Field>> = Vec::new();
    let mut needs: Vec<(bool, Vec<Step>, String)> =
        rows_contains.iter().map(|(p, t)| (false, p.clone(), t.clone())).collect();
    for f in &def.search.fields {
        let sel = &f.selector;
        let (Some(s), None) = (sel.selector.as_deref(), sel.text.as_ref()) else { continue };
        let (parent, path, contains) = path_of(s)?;
        for (sub, t) in contains {
            needs.push((parent, path.iter().chain(&sub).cloned().collect(), t));
        }
        let optional = sel.optional || sel.default().is_some();
        match slots.iter().position(|x| x.parent == parent && x.path == path) {
            Some(i) => {
                slots[i].fields.push(f.name.clone());
                slots[i].optional &= optional;
                readers[i].push(f);
            }
            None => {
                slots.push(Slot {
                    parent,
                    path,
                    fields: vec![f.name.clone()],
                    optional,
                    candidates: Vec::new(),
                    choice: 0,
                });
                readers.push(vec![f]);
            }
        }
    }
    for (k, (slot, fields)) in slots.iter_mut().zip(&readers).enumerate() {
        let last = slot
            .path
            .iter()
            .rev()
            .find_map(|s| if let Step::Member(m) = s { Some(m.as_str()) } else { None })
            .unwrap_or("");
        slot.candidates = candidates(fields, last, cats, site, &def.encoding, n, k);
    }
    for (parent, path, text) in needs {
        let i = match slots.iter().position(|x| x.parent == parent && x.path == path) {
            Some(i) => i,
            None => {
                slots.push(Slot {
                    parent,
                    path,
                    fields: Vec::new(),
                    optional: false,
                    candidates: vec![(0..n).map(|i| json!(format!("value {}", i + 1))).collect()],
                    choice: 0,
                });
                slots.len() - 1
            }
        };
        let c = std::mem::take(&mut slots[i].candidates);
        let mut with: Vec<Vec<Value>> =
            c.iter().map(|vals| vals.iter().map(|v| json!(format!("{text} {}", text_of(v)))).collect()).collect();
        with.extend(c);
        slots[i].candidates = with;
    }
    Ok(slots)
}

pub(crate) fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Category,
    CategoryDesc,
    Count,
    Size,
    Factor,
    Date,
    Imdb,
    OtherId,
    Year,
    Hash,
    Magnet,
    Link,
    Poster,
    Title,
    Description,
    Genre,
    Id,
    Other,
}

/// A field name without leading `_` and lower-cased.
fn role_name(field: &str) -> String {
    field.trim_start_matches('_').to_ascii_lowercase()
}

/// What a field holds, from its name, then from the member it reads. The bool says whether the
/// name decided it.
pub(crate) fn role(field: &str, member: &str) -> (Role, bool) {
    let by = |name: &str| -> Option<Role> {
        let n = name.trim_start_matches('_').to_ascii_lowercase();
        let has = |w: &str| n.contains(w);
        Some(if n == "categorydesc" || n == "category_desc" || n == "cat_name" {
            Role::CategoryDesc
        } else if n == "category"
            || n.starts_with("category_")
            || n == "categoryid"
            || n == "category_id"
            || n == "cat"
            || n == "catid"
        {
            Role::Category
        } else if n == "categorydesc" || n == "cat_name" {
            Role::CategoryDesc
        } else if has("volumefactor") || has("multiplier") || has("freeleech") || n == "minimumratio" {
            Role::Factor
        } else if has("seed") && !has("seedtime")
            || has("leech")
            || has("grabs")
            || has("snatch")
            || has("completed")
            || has("downloads")
            || has("peers")
            || has("files")
            || has("file_count")
            || has("filecount")
            || n == "num_file"
            || has("seedtime")
            || has("comments_count")
        {
            Role::Count
        } else if has("size") {
            Role::Size
        } else if has("date") || has("added") || has("created") || has("publish") || has("uploaded") || has("time") {
            Role::Date
        } else if has("imdb") {
            Role::Imdb
        } else if has("tmdb")
            || has("tvdb")
            || has("tvmaze")
            || has("rage")
            || has("trakt")
            || has("douban")
            || has("mal_id")
        {
            Role::OtherId
        } else if n == "year" {
            Role::Year
        } else if has("magnet") {
            Role::Magnet
        } else if has("hash") || has("btih") {
            Role::Hash
        } else if has("poster") || has("cover") || has("image") || has("pic") || has("thumb") || has("banner") {
            Role::Poster
        } else if has("download")
            || has("details")
            || has("comments")
            || has("link")
            || n == "url"
            || has("guid")
            || has("permalink")
            || has("torrent")
        {
            Role::Link
        } else if has("title") || n == "name" || has("filename") || n == "release" {
            Role::Title
        } else if has("desc") || has("tagline") || has("summary") {
            Role::Description
        } else if has("genre") || has("tags") {
            Role::Genre
        } else if n == "id" || n.ends_with("_id") {
            Role::Id
        } else {
            return None;
        })
    };
    match by(field) {
        Some(r) => (r, true),
        None => (by(member).unwrap_or(Role::Other), false),
    }
}

/// The fourth title of a page: text in the site's own script, written in its encoding, and
/// `Ünïcode`, which windows-1251, -1255, -1256 and -874 lack (written as character references
/// there).
fn local_title(encoding: &str) -> &'static str {
    match encoding.trim().to_ascii_lowercase().as_str() {
        "windows-1251" => "Шоу «Ёлки» Ünïcode & Co's S03 Complete 720p",
        "iso-8859-2" | "windows-1250" => "Árvíztűrő tükörfúrógép Łódź Ünïcode & Co's S03 Complete 720p",
        "iso-8859-1" | "windows-1252" => "Þórður & Ñandú Ünïcode & Co's S03 Complete 720p €",
        "windows-1255" => "סדרה חדשה Ünïcode & Co's S03 Complete 720p",
        "windows-1256" => "مسلسل جديد Ünïcode & Co's S03 Complete 720p",
        "windows-874" | "tis-620" => "ซีรีส์ใหม่ Ünïcode & Co's S03 Complete 720p",
        _ => "Ünïcode & Co's Show S03 Complete 720p",
    }
}

/// The candidates of one path: each a value per row, the likeliest first. `encoding` is the
/// definition's (one title is written in its script).
#[allow(clippy::too_many_arguments, reason = "each argument is one fact about the path the values are for")]
pub(crate) fn candidates(
    fields: &[&Field],
    member: &str,
    cats: &CategoryMap,
    site: &str,
    encoding: &str,
    n: usize,
    k: usize,
) -> Vec<Vec<Value>> {
    let per_row = |f: &dyn Fn(usize) -> Value| -> Vec<Value> { (0..n).map(f).collect() };
    let strings = |c: &Vec<Value>| -> Vec<Value> { c.iter().map(|v| json!(text_of(v))).collect() };

    // `case` keys first: every key shows up, and one row matches none when `*` catches it.
    let mut keys: Vec<&str> = Vec::new();
    let mut star = false;
    for f in fields {
        for (k, _) in f.selector.case() {
            if k == "*" {
                star = true;
            } else if !keys.contains(&k.as_str()) {
                keys.push(k);
            }
        }
    }
    if !keys.is_empty() {
        let typed = |k: &str| -> Value {
            match k {
                "True" => json!(true),
                "False" => json!(false),
                _ => k.parse::<i64>().map(|i| json!(i)).unwrap_or_else(|_| json!(k)),
            }
        };
        let pick = |i: usize| if star && i == keys.len() { "dredgr-other" } else { keys[i % keys.len()] };
        let a = per_row(&|i| typed(pick(i)));
        let b = strings(&a);
        return if a == b { vec![a] } else { vec![a, b] };
    }

    let roles: Vec<(Role, bool)> = fields.iter().map(|f| role(&f.name, member)).collect();
    let role = roles.iter().find(|(_, by_name)| *by_name).or(roles.first()).map_or(Role::Other, |r| r.0);
    let layout = fields
        .iter()
        .flat_map(|f| &f.selector.filters)
        .find(|f| f.name == "dateparse")
        .and_then(|f| f.args.first().cloned());
    // What the date's field appends before it parses the date (` 00:00:00 +03:00`).
    let appended: String = fields
        .iter()
        .find(|f| f.selector.filters.iter().any(|x| x.name == "dateparse"))
        .map(|f| {
            f.selector
                .filters
                .iter()
                .take_while(|x| x.name != "dateparse")
                .filter(|x| x.name == "append")
                .filter_map(|x| x.args.first().map(String::as_str))
                .collect()
        })
        .unwrap_or_default();
    let role = if layout.is_some() { Role::Date } else { role };

    let mut c: Vec<Vec<Value>> = Vec::new();
    match role {
        Role::Category | Role::CategoryDesc => {
            let mut ids: Vec<&str> = Vec::new();
            for m in &cats.mappings {
                let v = if role == Role::Category { Some(m.tracker.as_str()) } else { m.desc.as_deref() };
                if let Some(v) = v
                    && !ids.contains(&v)
                {
                    ids.push(v);
                }
            }
            if ids.is_empty() {
                c.push(per_row(&|i| json!(format!("category {i}"))));
            } else {
                let a = per_row(&|i| {
                    let id = ids[i % ids.len()];
                    id.parse::<i64>().map(|x| json!(x)).unwrap_or_else(|_| json!(id))
                });
                let b = strings(&a);
                c.push(a.clone());
                if b != a {
                    c.push(b);
                }
            }
        }
        Role::Count => {
            const V: [i64; 8] = [12, 0, 345, 3, 1, 27, 9999, 5];
            c.push(per_row(&|i| json!(V[(i + k) % V.len()])));
        }
        Role::Size => {
            const V: [i64; 8] = [
                1_288_490_189,
                734_003_200,
                52_428_800_000,
                1_048_576,
                4_700_000_000,
                123_456,
                9_876_543_210,
                2_147_483_648,
            ];
            c.push(per_row(&|i| json!(V[i % V.len()])));
            const T: [&str; 4] = ["1.2 GB", "700 MB", "48.83 GiB", "1 MB"];
            c.push(per_row(&|i| json!(T[i % T.len()])));
        }
        Role::Factor => {
            const V: [f64; 4] = [1.0, 0.5, 0.0, 2.0];
            c.push(per_row(&|i| if V[i % 4].fract() == 0.0 { json!(V[i % 4] as i64) } else { json!(V[i % 4]) }));
            c.push(per_row(&|i| json!(V[i % 4].to_string())));
        }
        Role::Date => {
            let unix = member.contains("unix") || member.contains("timestamp");
            let first = if unix { DateShape::Unix } else { DateShape::Iso };
            let then = if unix { DateShape::Iso } else { DateShape::Unix };
            // With a `dateparse` layout its own form first: text it does not read passes through
            // and another reader may then take it without the layout being tried.
            let order = if layout.is_some() {
                [
                    DateShape::Layout(false),
                    DateShape::Layout(true),
                    first,
                    then,
                    DateShape::Plain,
                    DateShape::Rfc,
                    DateShape::Ago,
                    DateShape::Time,
                ]
            } else {
                [
                    first,
                    DateShape::Layout(false),
                    DateShape::Layout(true),
                    then,
                    DateShape::Plain,
                    DateShape::Rfc,
                    DateShape::Ago,
                    DateShape::Time,
                ]
            };
            for shape in order {
                if matches!(shape, DateShape::Layout(_)) && layout.is_none() {
                    continue;
                }
                c.push(per_row(&|i| date_value(shape, i, layout.as_deref().unwrap_or(""))));
            }
            if let Some(layout) = layout.as_deref().and_then(|l| layout_head(l, &appended)) {
                c.push(per_row(&|i| date_value(DateShape::Layout(true), i, &layout)));
            }
        }
        Role::Imdb => {
            const V: [&str; 4] = ["tt0133093", "tt0944947", "tt10872600", "tt0111161"];
            c.push(per_row(&|i| json!(V[i % 4])));
            c.push(per_row(&|i| json!(V[i % 4][2..].parse::<i64>().unwrap())));
        }
        Role::OtherId => {
            const V: [i64; 4] = [603, 1399, 82, 121_361];
            c.push(per_row(&|i| json!(V[(i + k) % 4])));
            c.push(per_row(&|i| json!(V[(i + k) % 4].to_string())));
        }
        Role::Year => {
            c.push(per_row(&|i| json!(1999 + 7 * i as i64)));
            c.push(per_row(&|i| json!((1999 + 7 * i).to_string())));
        }
        Role::Hash => {
            c.push(per_row(&|i| json!(hash(i))));
            c.push(per_row(&|i| json!(hash(i).to_ascii_uppercase())));
        }
        Role::Magnet => {
            c.push(per_row(&|i| {
                json!(format!("magnet:?xt=urn:btih:{}&dn=Release+{i}&tr=udp%3A%2F%2F127.0.0.1%3A9%2Fannounce", hash(i)))
            }));
        }
        Role::Link => {
            let kind = fields
                .iter()
                .map(|f| role_name(&f.name))
                .find(|n| n.contains("download") || n.contains("details") || n.contains("comments"))
                .unwrap_or_default();
            let file = if kind.contains("download") {
                "download.php"
            } else if kind.contains("comments") {
                "comments.php"
            } else {
                "details.php"
            };
            // The first row relative, as many sites write them; the others absolute.
            c.push(per_row(&|i| {
                if i == 0 {
                    json!(format!("{file}?id={}", 1001 + i))
                } else {
                    json!(format!("{site}{file}?id={}", 1001 + i))
                }
            }));
            c.push(per_row(&|i| json!(format!("{site}{file}?id={}", 1001 + i))));
        }
        Role::Poster => {
            c.push(per_row(&|i| json!(format!("http://127.0.0.1:9/posters/{}.jpg", 1001 + i))));
        }
        Role::Title => {
            let v: [&str; 8] = [
                "The.Show.S01E02.1080p.WEB-DL.DDP5.1.H.264-GRP",
                "A Movie (1999) 2160p UHD BluRay x265 HDR",
                "Artist Name - Album Title (2024) [FLAC 24-96]",
                local_title(encoding),
                "Another.Movie.2023.720p.BluRay.x264-OTHER",
                "Daily Show 2024 01 15 480p",
                "Book Author - A Title (EPUB)",
                "Plain title",
            ];
            c.push(per_row(&|i| json!(v[i % v.len()])));
        }
        Role::Description => {
            c.push(per_row(&|i| json!(format!("A generated description, row {i}"))));
        }
        Role::Genre => {
            c.push(per_row(&|i| json!(if i % 2 == 0 { "Action, Science Fiction" } else { "Drama" })));
            c.push(per_row(&|i| if i % 2 == 0 { json!(["Action", "Science Fiction"]) } else { json!(["Drama"]) }));
        }
        Role::Id => {
            c.push(per_row(&|i| json!(1001 + i as i64)));
            c.push(per_row(&|i| json!((1001 + i).to_string())));
        }
        Role::Other => {
            c.push(per_row(&|i| json!(format!("value {}", i + 1))));
            c.push(per_row(&|i| json!(i as i64 + 1)));
            c.push(per_row(&|i| json!(i % 2 == 0)));
        }
    }
    c
}

/// A release's info hash: 40 hexadecimal digits, different per row.
fn hash(i: usize) -> String {
    let seed = format!("{:08x}", 0x9e37_79b9u32.wrapping_mul(i as u32 + 1));
    seed.repeat(5)
}

#[derive(Clone, Copy, Debug)]
enum DateShape {
    /// ISO 8601 in UTC with fractions, as Laravel writes it (`2026-07-15T21:30:00.000000Z`).
    Iso,
    /// The `dateparse` layout written out, without its zone (a filter appends one) or with it.
    Layout(bool),
    /// Seconds since 1970, as a number.
    Unix,
    /// `2026-07-15 21:30:00`.
    Plain,
    /// `Wed, 15 Jul 2026 21:30:00 +0000`.
    Rfc,
    /// `3 hours ago`.
    Ago,
    /// `22:30`, the time after a day word (`Today 22:30`).
    Time,
}

/// Instants per row (UTC): a summer evening that is the next day in Central Europe, a winter
/// morning, a late night in November, the night daylight saving time starts.
const INSTANTS: [(i64, u32, u32, u32, u32, u32); 4] =
    [(2026, 7, 15, 22, 30, 5), (2026, 1, 3, 8, 5, 9), (2026, 11, 10, 23, 59, 59), (2026, 3, 29, 1, 30, 0)];

fn date_value(shape: DateShape, i: usize, layout: &str) -> Value {
    let (y, mo, d, h, mi, s) = INSTANTS[i % INSTANTS.len()];
    let y = y - (i / INSTANTS.len()) as i64;
    match shape {
        DateShape::Iso => json!(format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.000000Z")),
        DateShape::Plain => json!(format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")),
        DateShape::Unix => {
            let days = dredgr_engine::date::days_from_civil(y, mo, d);
            json!(days * 86_400 + i64::from(h * 3600 + mi * 60 + s))
        }
        DateShape::Rfc => {
            const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            const W: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            let days = dredgr_engine::date::days_from_civil(y, mo, d);
            json!(format!(
                "{}, {d:02} {} {y:04} {h:02}:{mi:02}:{s:02} +0000",
                W[days.rem_euclid(7) as usize],
                M[mo as usize - 1]
            ))
        }
        DateShape::Ago => json!(format!("{} hours ago", i + 2)),
        DateShape::Time => json!(format!("{h:02}:{mi:02}")),
        DateShape::Layout(zone) => {
            let layout = if zone {
                layout.to_string()
            } else {
                layout
                    .trim_end_matches(" zzz")
                    .trim_end_matches("zzz")
                    .trim_end_matches(" zz")
                    .trim_end_matches(" K")
                    .to_string()
            };
            json!(dotnet_format(&layout, (y, mo, d, h, mi, s)))
        }
    }
}

/// The part of a date layout that is left for the page when a filter appends `appended`: the
/// layout cut where the rest, written out, has the appended text's shape (digits, letters, the
/// rest as they are: ` 00:00:00 +03:00` covers ` HH:mm:ss zzz`, `:00 +03:00` covers `:ss zzz`,
/// `+01:00` covers `zzz` and leaves the space before it). `None` when nothing is appended or
/// no cut fits.
fn layout_head(layout: &str, appended: &str) -> Option<String> {
    let shape = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    '9'
                } else if c.is_alphabetic() {
                    'a'
                } else if c == '-' {
                    '+'
                } else {
                    c
                }
            })
            .collect()
    };
    let want = shape(appended);
    if appended.is_empty() {
        return None;
    }
    let chars: Vec<char> = layout.chars().collect();
    (1..chars.len()).filter(|&i| chars[i] != chars[i - 1]).find_map(|i| {
        let rest: String = chars[i..].iter().collect();
        (shape(&dotnet_format(&rest, INSTANTS[0])) == want).then(|| chars[..i].iter().collect())
    })
}

/// A .NET custom date layout written out in the invariant culture (`yyyy`, `MMM`, `dddd`,
/// `hh`, `tt`, `zzz` as `+00:00`, quoted literals; other characters are written as they are).
pub(crate) fn dotnet_format(layout: &str, (y, mo, d, h, mi, s): (i64, u32, u32, u32, u32, u32)) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    let weekday = DAYS[dredgr_engine::date::days_from_civil(y, mo, d).rem_euclid(7) as usize];
    let month = MONTHS[mo as usize - 1];
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let mut out = String::new();
    let b: Vec<char> = layout.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '\'' || c == '"' {
            let end = b[i + 1..].iter().position(|&x| x == c).map_or(b.len(), |j| i + 1 + j);
            out.extend(&b[i + 1..end]);
            i = end + 1;
            continue;
        }
        if c == '\\' {
            out.extend(b.get(i + 1));
            i += 2;
            continue;
        }
        let run = b[i..].iter().take_while(|&&x| x == c).count();
        let piece = match (c, run) {
            ('y', 1) => (y % 100).to_string(),
            ('y', 2) => format!("{:02}", y % 100),
            ('y', _) => format!("{y:04}"),
            ('M', 1) => mo.to_string(),
            ('M', 2) => format!("{mo:02}"),
            ('M', 3) => month[..3].to_string(),
            ('M', _) => month.to_string(),
            ('d', 1) => d.to_string(),
            ('d', 2) => format!("{d:02}"),
            ('d', 3) => weekday[..3].to_string(),
            ('d', _) => weekday.to_string(),
            ('H', 1) => h.to_string(),
            ('H', _) => format!("{h:02}"),
            ('h', 1) => h12.to_string(),
            ('h', _) => format!("{h12:02}"),
            ('m', 1) => mi.to_string(),
            ('m', _) => format!("{mi:02}"),
            ('s', 1) => s.to_string(),
            ('s', _) => format!("{s:02}"),
            ('t', 1) => (if h < 12 { "A" } else { "P" }).to_string(),
            ('t', _) => (if h < 12 { "AM" } else { "PM" }).to_string(),
            ('z', 1) => "+0".into(),
            ('z', 2) => "+00".into(),
            ('z', _) | ('K', _) => "+00:00".into(),
            ('f' | 'F', n) => "0".repeat(n),
            _ => b[i..i + run].iter().collect(),
        };
        out.push_str(&piece);
        i += run;
    }
    out
}

/// The page: rows at their path, each row's slot values in place.
fn build(
    rows: &[Step],
    attribute: Option<&[Step]>,
    multiple: bool,
    count: Option<&[Step]>,
    slots: &[Slot],
    n: usize,
    omit: bool,
) -> String {
    let row = |i: usize, parent: bool| -> Value {
        let mut v = json!({});
        for s in slots.iter().filter(|s| s.parent == parent) {
            if omit && s.optional && i == n - 1 {
                continue;
            }
            put(&mut v, &s.path, s.candidates[s.choice][i].clone());
        }
        v
    };
    let list: Vec<Value> = match attribute {
        None => (0..n).map(|i| row(i, false)).collect(),
        Some(attr) if multiple => {
            let half = n.div_ceil(2);
            [(0, half), (half, n)]
                .into_iter()
                .map(|(from, to)| {
                    let mut outer = row(from, true);
                    put(&mut outer, attr, Value::Array((from..to).map(|i| row(i, false)).collect()));
                    outer
                })
                .collect()
        }
        Some(attr) => (0..n)
            .map(|i| {
                let mut outer = row(i, true);
                put(&mut outer, attr, row(i, false));
                outer
            })
            .collect(),
    };
    let mut page = Value::Null;
    put(&mut page, rows, Value::Array(list));
    if let Some(c) = count {
        put(&mut page, c, json!(n));
    }
    page.to_string()
}

/// Puts `v` at `path` under `root`, making objects and arrays on the way.
fn put(root: &mut Value, path: &[Step], v: Value) {
    match path.split_first() {
        None => *root = v,
        Some((Step::Member(name), rest)) => {
            if !root.is_object() {
                *root = json!({});
            }
            let next = root.as_object_mut().unwrap().entry(name.clone()).or_insert(Value::Null);
            put(next, rest, v);
        }
        Some((Step::Index(i), rest)) => {
            if !root.is_array() {
                *root = json!([]);
            }
            let a = root.as_array_mut().unwrap();
            while a.len() <= *i {
                a.push(json!({}));
            }
            put(&mut a[*i], rest, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_selectors() {
        let m = |s: &str| Step::Member(s.into());
        assert_eq!(path_of("data").unwrap(), (false, vec![m("data")], vec![]));
        assert_eq!(path_of("$").unwrap(), (false, vec![], vec![]));
        assert_eq!(path_of("..title_long").unwrap(), (true, vec![m("title_long")], vec![]));
        assert_eq!(path_of("files[0].name").unwrap(), (false, vec![m("files"), Step::Index(0), m("name")], vec![]));
        assert_eq!(
            path_of("data.data{{ if .Config.freeleech }}:not(a.b:contains(1)){{ else }}{{ end }}").unwrap(),
            (false, vec![m("data"), m("data")], vec![])
        );
        assert_eq!(path_of("free_button:contains(Only Upload)").unwrap().2, vec![(vec![], "Only Upload".to_string())]);
        assert_eq!(path_of("meta.poster:has(:contains(https))").unwrap().2, vec![(vec![], "https".to_string())]);
        assert_eq!(
            path_of("$:has(username:contains(dredgr))").unwrap(),
            (false, vec![], vec![(vec![m("username")], "dredgr".to_string())])
        );
        assert_eq!(path_of("release:not(:contains(\"a\")):not(:contains(\"e\"))").unwrap().2, vec![]);
    }

    #[test]
    fn dotnet_layouts_written_out() {
        let t = (2026, 7, 5, 9, 3, 7);
        assert_eq!(dotnet_format("MM/dd/yyyy HH:mm:ss zzz", t), "07/05/2026 09:03:07 +00:00");
        assert_eq!(dotnet_format("dd.MM.yyyy HH:mm", t), "05.07.2026 09:03");
        assert_eq!(
            dotnet_format("ddd, MMM d yyyy h:mm tt 'at' MMMM", (2026, 7, 15, 22, 30, 5)),
            "Wed, Jul 15 2026 10:30 PM at July"
        );
    }

    #[test]
    fn pages_put_values_on_their_paths() {
        let mut v = Value::Null;
        put(&mut v, &[Step::Member("a".into()), Step::Index(1), Step::Member("b".into())], json!(3));
        assert_eq!(v, json!({"a": [{}, {"b": 3}]}));
    }
}

#[cfg(test)]
mod local_titles {
    use super::local_title;
    use crate::corpus_search::in_encoding;

    /// Each encoding's title is written in its own bytes: only the characters of `Ünïcode` and
    /// `€` may be missing from it (and become character references), never the site's own script.
    #[test]
    fn local_titles_are_in_their_encodings() {
        for name in [
            "windows-1251",
            "ISO-8859-2",
            "windows-1250",
            "iso-8859-1",
            "ISO-8859-1",
            "windows-1252",
            "windows-1255",
            "windows-1256",
            "windows-874",
            "tis-620",
            "UTF-8",
        ] {
            let title = local_title(name);
            let (_, bytes) = in_encoding(name, title);
            let text = String::from_utf8_lossy(&bytes);
            let mut refs = Vec::new();
            for part in text.split("&#").skip(1) {
                let n: u32 = part.split(';').next().unwrap().parse().unwrap();
                refs.push(char::from_u32(n).unwrap());
            }
            assert!(refs.iter().all(|c| "Üï€".contains(*c)), "{name}: {refs:?} written as references");
            let decoded = dredgr_engine::encoding::lookup(name).unwrap().decode(&bytes).into_owned();
            let mut read = String::new();
            let mut rest = decoded.as_str();
            while let Some(at) = rest.find("&#") {
                read.push_str(&rest[..at]);
                let end = at + rest[at..].find(';').unwrap();
                read.push(char::from_u32(rest[at + 2..end].parse().unwrap()).unwrap());
                rest = &rest[end + 1..];
            }
            read.push_str(rest);
            assert_eq!(read, title, "{name}");
        }
    }
}
