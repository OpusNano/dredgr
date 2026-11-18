//! Loader behaviour on small hand-written definitions and on the rig's bench definitions.

use dredgr_engine::definition::{Definition, Diagnostic, Privacy, ResponseKind, Severity, load};

const MINIMAL: &str = r#"---
id: example
name: Example
description: "An example"
language: en-US
type: private
encoding: UTF-8
links:
  - https://example.invalid/
caps:
  categorymappings:
    - {id: 1, cat: Movies, desc: "Movies", default: true}
  modes:
    search: [q]
    tv-search: [q, season, ep]
search:
  paths:
    - path: browse.php
  inputs:
    search: "{{ .Keywords }}"
    empty:
  rows:
    selector: tr
  fields:
    title:
      selector: a
    _helper:
      text: 1.0
    size:
      selector: td.size
    seeders:
      text: no
"#;

fn clean(yaml: &str) -> Definition {
    let loaded = load(yaml);
    assert!(loaded.diagnostics.is_empty(), "unexpected diagnostics: {:#?}", loaded.diagnostics);
    loaded.definition.expect("definition")
}

fn errors(yaml: &str) -> Vec<Diagnostic> {
    let loaded = load(yaml);
    loaded.diagnostics.into_iter().filter(|d| d.severity == Severity::Error).collect()
}

/// `MINIMAL` with one line replaced.
fn with(from: &str, to: &str) -> String {
    assert!(MINIMAL.contains(from), "test bug: `{from}` not in MINIMAL");
    MINIMAL.replacen(from, to, 1)
}

#[test]
fn minimal_definition_loads_clean_with_defaults() {
    let def = clean(MINIMAL);
    assert_eq!(def.id, "example");
    assert_eq!(def.privacy, Some(Privacy::Private));
    assert_eq!(def.links, ["https://example.invalid/"]);
    assert!(def.test_link_torrent, "testlinktorrent defaults to true");
    assert!(!def.follow_redirect);
    assert_eq!(def.settings, None, "no settings key is different from an empty settings list");
    assert_eq!(def.caps.modes.search.as_deref(), Some(&["q".to_string()][..]));
    assert_eq!(def.caps.modes.movie_search, None);
    assert!(def.caps.category_mappings[0].default);
    let path = &def.search.paths[0];
    assert_eq!((path.path.as_str(), path.response, path.inherit_inputs), ("browse.php", ResponseKind::Html, true));
}

#[test]
fn values_are_kept_as_written() {
    let def = clean(MINIMAL);
    let field = |name: &str| def.search.fields.iter().find(|f| f.name == name).unwrap().selector.text.clone();
    assert_eq!(field("_helper").as_deref(), Some("1.0"));
    assert_eq!(field("seeders").as_deref(), Some("no"), "`no` is text, not a boolean");
    let inputs: Vec<(&str, &str)> = def.search.inputs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(inputs, [("search", "{{ .Keywords }}"), ("empty", "")]);
}

#[test]
fn field_order_is_source_order() {
    let def = clean(MINIMAL);
    let names: Vec<&str> = def.search.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["title", "_helper", "size", "seeders"]);
}

#[test]
fn empty_settings_list_is_not_absent() {
    let def = clean(&with("search:\n", "settings: []\nsearch:\n"));
    assert_eq!(def.settings, Some(vec![]));
}

/// A select or multi-select whose default is not among its options (korsar's `sort: t`) gives no
/// value to search with: the indexer must choose it (D-165 (4), D-281); every other kind, and a
/// definition without `settings`, leaves nothing to choose.
#[test]
fn a_default_not_among_the_options_must_be_chosen() {
    let settings = "settings:\n  - {name: user, type: text, label: User}\n  - {name: order, type: select, label: Order, default: asc, options: {asc: Up, desc: Down}}\n  - {name: sort, type: select, label: Sort, default: t, options: {time: Time, size: Size}}\n  - {name: cats, type: multi-select, label: Cats, defaults: [a, c], options: {a: A, b: B}}\n  - {name: none, type: select, label: None, options: {x: X}}\nsearch:\n";
    let def = clean(&with("search:\n", settings));
    let offered: Vec<bool> = def.settings.as_deref().expect("settings").iter().map(|s| s.default_offered()).collect();
    assert_eq!(offered, [true, true, false, false, false]);
    assert_eq!(def.unchosen(|_| false).map(|s| s.name.as_str()), Some("sort"));
    assert_eq!(def.unchosen(|n| n == "sort").map(|s| s.name.as_str()), Some("cats"));
    assert_eq!(def.unchosen(|n| n != "order").map(|s| s.name.as_str()), None);
    assert_eq!(clean(MINIMAL).unchosen(|_| false), None);
}

#[test]
fn unknown_keys_are_errors_with_path_and_line() {
    let yaml = with("  rows:\n    selector: tr\n", "  rows:\n    selector: tr\n    selectr: td\n");
    let errs = errors(&yaml);
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert_eq!((errs[0].path.as_str(), errs[0].message.as_str()), ("search.rows.selectr", "unknown key"));
    let line_of_typo = 1 + yaml.lines().position(|l| l.contains("selectr")).unwrap();
    assert_eq!(errs[0].line, line_of_typo);

    let errs = errors(&with("encoding: UTF-8\n", "encoding: UTF-8\nfolowredirect: true\n"));
    assert_eq!(errs[0].path, "folowredirect");
}

#[test]
fn wrong_shapes_are_errors() {
    assert_eq!(errors(&with("encoding: UTF-8\n", "encoding: UTF-8\nfollowredirect: yes\n"))[0].message, "expected true or false");
    assert_eq!(errors(&with("type: private", "type: secret"))[0].path, "type");
    assert_eq!(errors(&with("encoding: UTF-8\n", "encoding: UTF-8\nrequestDelay: fast\n"))[0].path, "requestDelay");
    assert_eq!(errors(&with("    - path: browse.php\n", "    - path: browse.php\n      response:\n        type: yaml\n"))[0].path, "search.paths[0].response.type");
    assert_eq!(errors(&with("    selector: tr\n", "    selector: [a, b]\n"))[0].path, "search.rows.selector");
}

#[test]
fn missing_required_parts_are_errors() {
    let paths = |yaml: &str| errors(yaml).into_iter().map(|d| d.path).collect::<Vec<_>>();
    assert_eq!(paths(&with("id: example\n", "")), ["id"]);
    assert_eq!(paths(&with("links:\n  - https://example.invalid/\n", "")), ["links"]);
    assert_eq!(paths(&with("    search: [q]\n", "")), ["caps.modes.search"]);
    assert_eq!(paths(&with("    size:\n      selector: td.size\n", "")), ["search.fields.size"]);
    assert_eq!(paths(&with("  paths:\n    - path: browse.php\n", "")), ["search.paths"]);
    assert!(paths("id: x\n").len() >= 8);
}

#[test]
fn duplicate_keys_are_errors() {
    let errs = errors(&with("name: Example\n", "name: Example\nname: Again\n"));
    assert_eq!((errs.len(), errs[0].path.as_str()), (1, "name"));
}

#[test]
fn field_names_and_modifiers_are_checked() {
    let field = |name: &str| with("    _helper:\n", &format!("    {name}:\n"));
    for ok in ["title_default", "category|noappend", "title|append", "_", "_my-var", "imdbid", "description_long_1"] {
        assert!(errors(&field(ok)).is_empty(), "{ok} should be accepted: {:?}", errors(&field(ok)));
    }
    for bad in ["tittle", "seeders|append", "title|prepend", "helper"] {
        assert_eq!(errors(&field(bad)).len(), 1, "{bad} should be rejected");
    }
}

#[test]
fn filter_args_accept_one_value_or_a_list() {
    let yaml = with("    title:\n      selector: a\n", "    title:\n      selector: a\n      filters:\n        - name: querystring\n          args: id\n        - name: replace\n          args: [\"a\", \"\"]\n        - name: trim\n");
    let def = clean(&yaml);
    let filters = &def.search.fields[0].selector.filters;
    assert_eq!(filters[0].args, ["id"]);
    assert_eq!(filters[1].args, ["a", ""], "an empty quoted argument is kept");
    assert!(filters[2].args.is_empty());
}

#[test]
fn invalid_yaml_is_one_error_and_no_definition() {
    let loaded = load("id: [unclosed\n");
    assert!(loaded.definition.is_none());
    assert_eq!(loaded.diagnostics.len(), 1);
    assert!(loaded.diagnostics[0].message.starts_with("not valid YAML"));
}

#[test]
fn bench_definitions_load_clean() {
    for file in ["dredgrbenchjson.yml", "dredgrbenchhtml.yml"] {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/").to_string() + file;
        let def = clean(&std::fs::read_to_string(&path).expect(&path));
        assert_eq!(def.privacy, Some(Privacy::Public));
        assert_eq!(def.settings, Some(vec![]));
    }
}

#[test]
fn filters_are_compiled_and_placed() {
    let field_filter = |filter: &str| with("    title:\n      selector: a\n", &format!("    title:\n      selector: a\n      filters:\n{filter}"));
    // Clean: known filters with valid arguments.
    clean(&field_filter("        - name: dateparse\n          args: \"yyyy-MM-dd HH:mm zzz\"\n        - name: split\n          args: [\"/\", -1]\n"));
    // Each of these is one error at the filter.
    for bad in [
        "        - name: nosuch\n",
        "        - name: dateparse\n          args: \"yyyy g\"\n",
        "        - name: split\n          args: [\"//\", 1]\n",
        "        - name: replace\n          args: x\n",
        "        - name: andmatch\n",
    ] {
        let errs = errors(&field_filter(bad));
        assert_eq!(errs.len(), 1, "{bad}: {errs:#?}");
        assert!(errs[0].path.starts_with("search.fields.title.filters[0]"), "{errs:#?}");
    }
    // `andmatch` and the dump filters are allowed on rows; value filters are not.
    clean(&with("    selector: tr\n", "    selector: tr\n    filters:\n      - name: andmatch\n        args: 66\n      - name: strdump\n"));
    let errs = errors(&with("    selector: tr\n", "    selector: tr\n    filters:\n      - name: tolower\n"));
    assert_eq!(errs.len(), 1, "{errs:#?}");
}

#[test]
fn json_selectors_are_compiled_in_json_definitions() {
    let json = with("    - path: browse.php\n", "    - path: api\n      response:\n        type: json\n");
    let def = clean(&json);
    assert_eq!(def.search.paths[0].response, ResponseKind::Json);
    let errs = errors(&json.replacen("    selector: tr\n", "    selector: data[*]\n", 1));
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert_eq!(errs[0].path, "search.rows.selector");
    let errs = errors(&json.replacen("      selector: a\n", "      selector: a:first\n", 1));
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert_eq!(errs[0].path, "search.fields.title.selector");
    // A templated selector is checked as a template only.
    clean(&json.replacen("    selector: tr\n", "    selector: \"data{{ if .Config.x }}:not(y){{ else }}{{ end }}\"\n", 1));
    // In an HTML definition selectors are CSS: CSS that is no JSON selector loads clean, and
    // text that is no CSS is an error.
    clean(&with("    selector: tr\n", "    selector: \"tr + tr:has(> td:nth-child(2n+1)):contains('x')\"\n"));
    let errs = errors(&with("    selector: tr\n", "    selector: data[*]\n"));
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert!(errs[0].message.starts_with("CSS selector does not compile"), "{errs:#?}");
}

#[test]
fn login_selectors_are_compiled_as_css() {
    let login = "login:\n  path: login.php\n  method: form\n  form: form#login\n  inputs:\n    user: x\n  error:\n    - selector: div.error\n      message:\n        selector: span.reason\n  test:\n    path: index.php\n    selector: a[href=\"logout.php\"]\n\nsearch:\n";
    let def = clean(&with("search:\n", login));
    let l = def.login.expect("login");
    assert!(l.form.as_ref().and_then(|f| f.css()).is_some());
    assert!(l.error[0].selector.css().is_some());
    assert!(l.error[0].message.as_ref().and_then(|m| m.selector.as_ref()).and_then(|s| s.css()).is_some());
    for (bad, path) in [("form: form#login", "login.form"), ("    - selector: div.error", "login.error[0].selector"), ("    selector: a[href=\"logout.php\"]", "login.test.selector")] {
        let broken = with("search:\n", login).replacen(bad, &format!("{bad}:hover"), 1);
        let errs = errors(&broken);
        assert_eq!(errs.len(), 1, "{bad}: {errs:#?}");
        assert!(errs[0].path.starts_with(path), "{bad}: {errs:#?}");
    }
}

#[test]
fn download_block_probes_load_clean() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/");
    let mut n = 0;
    for e in std::fs::read_dir(dir).expect("rig/defs") {
        let path = e.expect("entry").path();
        if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("dredgrdl")) {
            let def = clean(&std::fs::read_to_string(&path).expect("probe"));
            assert!(def.download.is_some(), "{}", path.display());
            n += 1;
        }
    }
    assert_eq!(n, 7);
}
