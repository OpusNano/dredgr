//! The HTML search flow end to end, without a network. Each rule here was observed in Prowlarr
//! 2.7.0 through `cargo xtask compare` (probe definitions `rig/defs/dredgrprobe{html,after,dh}.yml`,
//! D-048); the golden replay in `xtask` checks the same against Prowlarr's recorded answers.

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Outcome, Query, Response, SearchError, run_blocking};

const SITE: &str = "http://127.0.0.1:18100/site/x/";

fn compile(fields: &str, rows: &str) -> CompiledDefinition {
    let text = format!(
        "---\nid: t\nname: t\ndescription: t\nlanguage: en-US\ntype: public\nencoding: UTF-8\nlinks:\n  - {SITE}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\
         settings: []\nsearch:\n  paths:\n    - path: browse.php\n  rows:\n{rows}\n  fields:\n{fields}\n"
    );
    CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}\n{text}"))
}

/// The fields every release needs, after the ones under test.
// The download link differs per row (from the title): rows with one guid are kept once.
const BASE: &str = "    category:\n      text: 1\n    download:\n      text: \"dl/{{ .Result.title }}\"\n    size:\n      text: 1 GB\n    seeders:\n      text: 1\n    date:\n      text: \"1730973600\"\n";

fn run(def: &CompiledDefinition, page: &str) -> Result<Outcome, SearchError> {
    let config = Config::new(&def.definition, SITE);
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock), |_| Response {
        status: 200,
        headers: Vec::new(),
        body: page.as_bytes().to_vec(),
    })
}

fn titles(def: &CompiledDefinition, page: &str) -> Vec<String> {
    run(def, page).unwrap_or_else(|e| panic!("{e}")).releases.iter().map(|r| r.title().to_string()).collect()
}

fn page(rows: &str) -> String {
    format!("<html><body><table id=\"t\"><tbody>\n{rows}\n</tbody></table></body></html>")
}

#[test]
fn text_is_trimmed_text_content() {
    let def = compile(&format!("    title:\n      selector: td.a\n{BASE}"), "    selector: tr");
    let p = page("<tr><td class=\"a\">\n  &nbsp;Lead <b>bold</b>  and\ttab<script>s()</script><br><!-- c -->x&amp;y \n</td></tr>");
    assert_eq!(titles(&def, &p), ["Lead bold  and\ttabs()x&y"]);
}

#[test]
fn a_selector_can_find_the_row_itself() {
    let def = compile(&format!("    _self:\n      selector: tr.r\n    title:\n      text: \"{{{{ .Result._self }}}}\"\n{BASE}"), "    selector: tr.r");
    assert_eq!(titles(&def, &page("<tr class=\"r\"><td>A</td><td>B</td></tr>")), ["AB"]);
}

#[test]
fn case_keys_match_the_element_itself_and_no_match_is_empty() {
    let fields = "    _self:\n      selector: td.c\n      case:\n        td.c: self\n    _star:\n      selector: td.leaf\n      case:\n        \"*\": star\n    _none:\n      selector: td.c\n      case:\n        i.none: x\n      optional: true\n      default: DEF\n    title:\n      text: \"{{ .Result._self }}|{{ .Result._star }}|{{ .Result._none }}|\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr");
    assert_eq!(titles(&def, &page("<tr><td class=\"c\">C <span>in</span></td><td class=\"leaf\">L</td></tr>")), ["self|star||"]);
}

/// `case` on a field without `selector` tries its keys on the row: in key order (not document
/// order), the row itself included. The row's one walk answers these keys for the fields before
/// the first `remove`; a field with `remove` tries its keys after removing, and later fields see
/// the row without what was removed.
#[test]
fn case_keys_on_the_row_go_in_key_order_and_see_removals() {
    let fields = "    _first:\n      case:\n        b.late: late\n        i.early: early\n    _row:\n      case:\n        tr.r: row\n        i.early: early\n\
                  \x20   _none:\n      case:\n        u.none: x\n    _rm:\n      remove: i.early\n      case:\n        i.early: still\n        \"*\": gone\n\
                  \x20   _after:\n      case:\n        i.early: still\n        b.late: late2\n\
                  \x20   title:\n      text: \"{{ .Result._first }}|{{ .Result._row }}|{{ .Result._none }}|{{ .Result._rm }}|{{ .Result._after }}|\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr");
    let p = page("<tr class=\"r\"><td><i class=\"early\">E</i></td><td><b class=\"late x\">L</b></td></tr>");
    assert_eq!(titles(&def, &p), ["late|row||gone|late2|"]);
}

#[test]
fn attribute_is_literal_and_a_missing_one_is_not_a_failure() {
    let fields = "    _a:\n      selector: td\n      attribute: data-x\n    _b:\n      selector: td\n      attribute: data-none\n      optional: true\n      default: DEF\n    title:\n      text: \"{{ .Result._a }}|{{ .Result._b }}\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr");
    assert_eq!(titles(&def, &page("<tr><td data-x=\"X &amp; Y\">t</td></tr>")), ["X & Y|DEF"]);
}

#[test]
fn remove_is_for_good() {
    let fields = "    _rm:\n      selector: td\n      remove: a, img\n    _gone:\n      selector: td a\n      optional: true\n      default: GONE\n    title:\n      text: \"{{ .Result._rm }}|{{ .Result._gone }}\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr");
    assert_eq!(titles(&def, &page("<tr><td><a>A</a>B<img>C</td></tr>")), ["BC|GONE"]);
}

#[test]
fn after_moves_the_next_rows_children_into_the_row() {
    let fields = "    _nth:\n      selector: \"td:nth-child(3)\"\n    title:\n      selector: td.t\n      filters:\n        - name: append\n          args: \"|{{ .Result._nth }}\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr\n    after: 1");
    let p = page("<tr><td class=\"t\">A</td><td>a</td></tr><tr><td>A2</td></tr><tr><td class=\"t\">B</td><td>b</td></tr><tr><td>B2</td></tr>");
    assert_eq!(titles(&def, &p), ["A|A2", "B|B2"]);
    // A last row without its partner fails the search, as in Prowlarr ("Index was out of range").
    let odd = page("<tr><td class=\"t\">A</td><td>a</td></tr><tr><td>A2</td></tr><tr><td class=\"t\">C</td></tr>");
    assert!(matches!(run(&def, &odd), Err(SearchError::Response(_))));
}

#[test]
fn date_headers_come_from_earlier_in_the_document_and_rows_without_one_are_dropped() {
    let rows = "    selector: \"table#t tr.r\"\n    dateheaders:\n      selector: tr.dh\n      filters:\n        - name: append\n          args: \" 12:00:00 +00:00\"\n        - name: dateparse\n          args: \"yyyy-MM-dd HH:mm:ss zzz\"";
    let fields = "    title:\n      selector: td\n    category:\n      text: 1\n    download:\n      text: \"dl/{{ .Result.title }}\"\n    size:\n      text: 1 GB\n    seeders:\n      text: 1\n";
    let def = compile(fields, rows);
    let p = "<html><body><table id=\"t\"><tbody><tr class=\"r\"><td>orphan</td></tr><tr class=\"dh\"><td>2024-11-05</td></tr></tbody>\
             <tbody><tr class=\"r\"><td>one</td></tr><tr class=\"dh\"><td>2024-11-04</td></tr><tr class=\"r\"><td>two</td></tr></tbody></table></body></html>";
    let out = run(&def, p).unwrap();
    let got: Vec<(String, i64)> = out.releases.iter().map(|r| (r.title().to_string(), r.published.0)).collect();
    assert_eq!(got, [("one".to_string(), 1_730_808_000), ("two".to_string(), 1_730_721_600)]);
}
