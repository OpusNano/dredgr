//! The HTML search flow end to end, without a network. Each rule here was observed in Prowlarr
//! 2.7.0 through `cargo xtask compare` (probe definitions
//! `rig/defs/dredgrprobe{html,after,dh}.yml`); the golden replay in `xtask` checks the same against
//! Prowlarr's recorded answers.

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

/// The fields every release needs, after the ones under test. The download link, and so the
/// guid, differs per row.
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
    let p = page(
        "<tr><td class=\"a\">\n  &nbsp;Lead <b>bold</b>  and\ttab<script>s()</script><br><!-- c -->x&amp;y \n</td></tr>",
    );
    assert_eq!(titles(&def, &p), ["Lead bold  and\ttabs()x&y"]);
}

#[test]
fn a_selector_can_find_the_row_itself() {
    let def = compile(
        &format!("    _self:\n      selector: tr.r\n    title:\n      text: \"{{{{ .Result._self }}}}\"\n{BASE}"),
        "    selector: tr.r",
    );
    assert_eq!(titles(&def, &page("<tr class=\"r\"><td>A</td><td>B</td></tr>")), ["AB"]);
}

#[test]
fn case_keys_match_the_element_itself_and_no_match_is_empty() {
    let fields = "    _self:\n      selector: td.c\n      case:\n        td.c: self\n    _star:\n      selector: td.leaf\n      case:\n        \"*\": star\n    _none:\n      selector: td.c\n      case:\n        i.none: x\n      optional: true\n      default: DEF\n    title:\n      text: \"{{ .Result._self }}|{{ .Result._star }}|{{ .Result._none }}|\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr");
    assert_eq!(
        titles(&def, &page("<tr><td class=\"c\">C <span>in</span></td><td class=\"leaf\">L</td></tr>")),
        ["self|star||"]
    );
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
    let p = page(
        "<tr><td class=\"t\">A</td><td>a</td></tr><tr><td>A2</td></tr><tr><td class=\"t\">B</td><td>b</td></tr><tr><td>B2</td></tr>",
    );
    assert_eq!(titles(&def, &p), ["A|A2", "B|B2"]);
}

/// A last row without enough rows after it is left out as a row that cannot be read,
/// the full groups before it kept; Prowlarr fails the whole search ("Index was out of range",
/// `dredgrprobeafter` `odd`). A page of only such a row fails, with its reason.
#[test]
fn an_incomplete_last_group_of_after_rows_is_left_out() {
    let fields = "    _nth:\n      selector: \"td:nth-child(3)\"\n    title:\n      selector: td.t\n      filters:\n        - name: append\n          args: \"|{{ .Result._nth }}\"\n";
    let def = compile(&format!("{fields}{BASE}"), "    selector: tr\n    after: 2");
    let odd = page(
        "<tr><td class=\"t\">A</td><td>a</td></tr><tr><td>A2</td></tr><tr><td>A3</td></tr>\
         <tr><td class=\"t\">C</td><td>c</td></tr><tr><td>C2</td></tr>",
    );
    let out = run(&def, &odd).unwrap();
    assert_eq!(out.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["A|A2"]);
    let unread = out.unread.expect("the last group left out");
    assert_eq!(
        (unread.rows, unread.first.as_str()),
        (1, "row 1: rows.after is 2, but the page ends with 2 of the torrent's 3 rows")
    );
    assert!(!out.releases.iter().any(|r| r.title().contains('C')), "its rows were not merged into the row before it");

    let alone = page("<tr><td class=\"t\">C</td><td>c</td></tr>");
    assert!(
        matches!(run(&def, &alone), Err(SearchError::Row(m)) if m == "row 0: rows.after is 2, but the page ends with 1 of the torrent's 3 rows")
    );
    let need =
        compile(&format!("    _need:\n      selector: td.need\n{fields}{BASE}"), "    selector: tr\n    after: 2");
    assert!(matches!(run(&need, &odd), Err(SearchError::Row(m)) if m.starts_with("row 0: ") && m.contains("_need")));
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

/// A definition with `search.error` checks (`error`, YAML at the `error:` key's depth), a
/// `login` block (empty: none) and the path's response type.
fn with_checks(error: &str, login: &str, kind: &str) -> CompiledDefinition {
    let rows = if kind == "xml" { "rss > channel > item" } else { "table#t > tbody > tr" };
    let text = format!(
        "---\nid: t\nname: t\ndescription: t\nlanguage: en-US\ntype: private\nencoding: UTF-8\nlinks:\n  - {SITE}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\
         settings: []\n{login}search:\n  paths:\n    - path: browse.php\n      response:\n        type: {kind}\n{error}  rows:\n    selector: \"{rows}\"\n  fields:\n    title:\n      selector: td, title\n{BASE}"
    );
    CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}\n{text}"))
}

/// Each answer in turn (the last one again after the end), served as `text/html`; the requests'
/// URLs.
fn run_pages(def: &CompiledDefinition, pages: &[&str]) -> (Result<Outcome, SearchError>, Vec<String>) {
    let config = Config::new(&def.definition, SITE);
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    let mut urls = Vec::new();
    let out = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock), |req| {
        let body = pages[urls.len().min(pages.len() - 1)].as_bytes().to_vec();
        urls.push(req.url.clone());
        Response { status: 200, headers: vec![("content-type".into(), "text/html".into())], body }
    });
    (out, urls)
}

const CHECKS: &str = "  error:\n    - selector: \"div.error:not(:contains(\\\"no results\\\"))\"\n    - selector: div.warn\n      message:\n        selector: div.warn span\n    - selector: div.fixed\n      message:\n        text: \"site is down\"\n";

/// A 200 page without rows whose `search.error` check matches fails the search with
/// the check's message (Prowlarr answers "no results"); a page with rows keeps them (as
/// Prowlarr), a page whose checks find nothing is no results.
#[test]
fn an_error_check_on_a_page_without_rows_fails_the_search() {
    let def = with_checks(CHECKS, "", "html");
    let fails = |body: &str| match run(&def, &format!("<html><body>{body}{}</body></html>", page(""))) {
        Err(SearchError::SiteSays(m)) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(fails("<div class=\"error\"> Search <b>failed</b>, try later </div>"), "Search failed, try later");
    assert_eq!(fails("<div class=\"warn\">Warning: <span>Too many requests</span></div>"), "Too many requests");
    assert_eq!(fails("<div class=\"fixed\">Wartung</div>"), "site is down");
    assert_eq!(
        fails("<div class=\"fixed\">x</div><div class=\"error\">first</div>"),
        "first",
        "the first check that matches"
    );
    assert_eq!(SearchError::SiteSays("x".into()).to_string(), "the site says: x");
    let empty = run(
        &def,
        &format!("<html><body><div class=\"error\">There are no results found.</div>{}</body></html>", page("")),
    )
    .unwrap();
    assert!(empty.releases.is_empty());
    assert!(run(&def, &page("")).unwrap().releases.is_empty());
    let rows = format!(
        "<html><body><div class=\"error\">Search failed</div>{}</body></html>",
        page("<tr><td>A</td></tr><tr><td>B</td></tr>")
    );
    assert_eq!(titles(&def, &rows), ["A", "B"]);
}

/// A page that means "log in first" (the login's `test` finds nothing) is logged in for and
/// asked again before its error check counts; the page after the login fails by its check.
#[test]
fn a_page_meaning_log_in_first_logs_in_before_its_error_check_counts() {
    let login = "login:\n  method: post\n  path: login.php\n  inputs:\n    u: x\n  test:\n    path: index.php\n    selector: a.logout\n";
    let def = with_checks(CHECKS, login, "html");
    let away = "<html><body><div class=\"error\">Please log in</div></body></html>";
    let (out, urls) = run_pages(&def, &[away]);
    assert!(matches!(out, Err(SearchError::SiteSays(ref m)) if m == "Please log in"), "{out:?}");
    assert_eq!(urls.len(), 3, "search, login, search again: {urls:?}");
    assert!(urls[1].ends_with("login.php"), "{urls:?}");
    let inside = "<html><body><a class=\"logout\">out</a><div class=\"error\">Search failed</div></body></html>";
    let (out, urls) = run_pages(&def, &[inside]);
    assert!(matches!(out, Err(SearchError::SiteSays(ref m)) if m == "Search failed"), "{out:?}");
    assert_eq!(urls.len(), 1);
}

/// On an XML path a document that is Torznab's `<error>` alone fails the search with its
/// description and code, checks or not (the 27 upstream XML definitions are Torznab APIs and
/// have none); the definition's own check wins when it matches; `<error>` elsewhere in a feed,
/// and an HTML path's `<error>` root, are read as before.
#[test]
fn a_torznab_error_document_fails_an_xml_search() {
    let def = with_checks("", "", "xml");
    let fails = |body: &str| match run(&def, &format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{body}")) {
        Err(SearchError::SiteSays(m)) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        fails("<error code=\"100\" description=\"Incorrect user credentials\"/>"),
        "Incorrect user credentials (Torznab error 100)"
    );
    assert_eq!(fails("<ERROR code=\" 429 \" description=\"\"/>"), "Torznab error 429");
    assert_eq!(fails("<error description=\"Request limit reached\"></error>"), "Request limit reached");
    assert_eq!(fails("<error/>"), "Torznab error");
    let feed = "<?xml version=\"1.0\"?><rss><channel><error code=\"100\" description=\"x\"/></channel></rss>";
    assert!(run(&def, feed).unwrap().releases.is_empty());
    let checked = with_checks(
        "  error:\n    - selector: error\n      message:\n        selector: error\n        attribute: description\n",
        "",
        "xml",
    );
    assert!(
        matches!(run(&checked, "<error code=\"100\" description=\"Bad key\"/>"), Err(SearchError::SiteSays(m)) if m == "Bad key")
    );
    assert!(run(&with_checks("", "", "html"), "<error code=\"100\" description=\"x\"/>").unwrap().releases.is_empty());
}

/// A row that cannot be read (a required field finds nothing, an info hash that is
/// none, a date header that cannot be read) is left out and the page's other rows are kept;
/// Prowlarr fails the whole search on it. A page none of whose rows can be read fails, with the
/// first row's reason.
#[test]
fn a_row_that_cannot_be_read_is_left_out_of_a_page_with_others() {
    let fields = format!(
        "    title:\n      selector: td.t\n    _need:\n      selector: td.need\n    infohash:\n      selector: td.h\n      optional: true\n{BASE}"
    );
    let def = compile(&fields, "    selector: tr");
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let p = page(&format!(
        "<tr><td class=\"t\">A</td><td class=\"need\">1</td></tr>\
         <tr><td class=\"t\">no need</td></tr>\
         <tr><td class=\"t\">bad hash</td><td class=\"need\">1</td><td class=\"h\">xyz</td></tr>\
         <tr><td class=\"t\">C</td><td class=\"need\">1</td><td class=\"h\">{hash}</td></tr>"
    ));
    let out = run(&def, &p).unwrap();
    let r = out.releases.to_vec();
    assert_eq!(r.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["A", "C"]);
    assert_eq!(r[1].infohash.as_deref(), Some(hash));
    assert_eq!(r[1].download.as_deref(), Some("http://127.0.0.1:18100/site/x/dl/C"));
    let unread = out.unread.expect("rows left out");
    assert_eq!(unread.rows, 2);
    assert!(unread.first.starts_with("row 1: ") && unread.first.contains("_need"), "{unread:?}");

    let none = page(
        "<tr><td class=\"t\">x</td></tr><tr><td class=\"t\">y</td><td class=\"need\">1</td><td class=\"h\">xyz</td></tr>",
    );
    assert!(matches!(run(&def, &none), Err(SearchError::Row(m)) if m.starts_with("row 0: ") && m.contains("_need")));
    let dropped = run(&def, &page("<tr><td class=\"t\"></td><td class=\"need\">1</td></tr>")).unwrap();
    assert!(
        dropped.releases.is_empty() && dropped.unread.is_none(),
        "rows a filter drops were read, not unreadable: {dropped:?}"
    );
}

#[test]
fn a_row_whose_date_header_cannot_be_read_is_left_out() {
    let rows = "    selector: \"table#t tr.r\"\n    dateheaders:\n      selector: tr.dh\n      filters:\n        - name: dateparse\n          args: \"yyyy-MM-dd\"";
    let fields = "    title:\n      selector: td\n    category:\n      text: 1\n    download:\n      text: \"dl/{{ .Result.title }}\"\n    size:\n      text: 1 GB\n    seeders:\n      text: 1\n";
    let def = compile(fields, rows);
    let p = "<html><body><table id=\"t\"><tbody><tr class=\"dh\"><td>yesterday-ish</td></tr><tr class=\"r\"><td>odd</td></tr>\
             <tr class=\"dh\"><td>2024-11-04</td></tr><tr class=\"r\"><td>two</td></tr></tbody></table></body></html>";
    let out = run(&def, p).unwrap();
    assert_eq!(out.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["two"]);
    assert!(out.unread.is_some_and(|u| u.rows == 1 && u.first.starts_with("row 0: ")));
}

/// A page that means "log in first" is asked again after the login: its rows, the unreadable
/// ones too, are forgotten, so only the page after the login counts.
#[test]
fn the_rows_left_out_of_a_page_meaning_log_in_first_are_forgotten() {
    let text = format!(
        "---\nid: t\nname: t\ndescription: t\nlanguage: en-US\ntype: private\nencoding: UTF-8\nlinks:\n  - {SITE}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\
         settings: []\nlogin:\n  method: post\n  path: login.php\n  inputs:\n    u: x\n  test:\n    path: index.php\n    selector: a.logout\n\
         search:\n  paths:\n    - path: browse.php\n  rows:\n    selector: \"table#t > tbody > tr\"\n  fields:\n    title:\n      selector: td.t\n    _need:\n      selector: td.need\n{BASE}"
    );
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}"));
    let away = page("<tr><td class=\"t\">A</td><td class=\"need\">1</td></tr><tr><td class=\"t\">bad</td></tr>");
    let inside =
        format!("<a class=\"logout\">out</a>{}", page("<tr><td class=\"t\">A</td><td class=\"need\">1</td></tr>"));
    let (out, urls) = run_pages(&def, &[&away, "<html></html>", &inside]);
    let out = out.unwrap();
    assert_eq!(urls.len(), 3, "search, login, search again: {urls:?}");
    assert_eq!(out.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["A"]);
    assert_eq!(out.unread, None);
}

/// A windows-1251 definition reads a page as UTF-8 when the page says so (a UTF-8
/// charset header or byte order mark) and its bytes are UTF-8: search rows, the login `test`
/// on a search page and a login's error check. A UTF-8 page that does not say so, and a page in
/// windows-1251 under a wrong UTF-8 header, read in windows-1251 as in Prowlarr.
#[test]
fn a_page_that_says_utf8_and_is_reads_as_utf8_on_a_legacy_definition() {
    let login = "login:\n  method: post\n  path: login.php\n  inputs:\n    u: x\n  error:\n    - selector: div.error\n  test:\n    path: index.php\n    selector: \"a:contains(\\\"Выход\\\")\"\n";
    let text = format!(
        "---\nid: t\nname: t\ndescription: t\nlanguage: ru-RU\ntype: private\nencoding: windows-1251\nlinks:\n  - {SITE}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\
         settings: []\n{login}search:\n  paths:\n    - path: browse.php\n  rows:\n    selector: \"table#t > tbody > tr\"\n  fields:\n    title:\n      selector: td\n{BASE}"
    );
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}\n{text}"));
    let cp1251 = |s: &str| -> Vec<u8> {
        s.chars()
            .map(|c| match c {
                'А'..='я' => (u32::from(c) - 0x410 + 0xC0) as u8,
                c if c.is_ascii() => c as u8,
                c => panic!("{c}"),
            })
            .collect()
    };
    const UTF8: &str = "text/html; charset=utf-8";
    let run = |search: (&str, Vec<u8>), login: Vec<u8>| {
        let config = Config::new(&def.definition, SITE);
        let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
        let mut urls = Vec::new();
        let out = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock), |req| {
            urls.push(req.url.clone());
            let (ct, body) =
                if req.url.ends_with("login.php") { (UTF8, login.clone()) } else { (search.0, search.1.clone()) };
            Response { status: 200, headers: vec![("content-type".into(), ct.into())], body }
        });
        (out, urls)
    };
    let inside = "<html><body><a href=\"/out\">Выход</a><table id=\"t\"><tbody><tr><td>Привет</td></tr></tbody></table></body></html>";
    let titles = |out: Result<Outcome, SearchError>| {
        out.unwrap_or_else(|e| panic!("{e}")).releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>()
    };
    let (out, urls) = run((UTF8, inside.as_bytes().to_vec()), Vec::new());
    assert_eq!((titles(out), urls.len()), (vec!["Привет".to_string()], 1));
    let bom = [&b"\xEF\xBB\xBF"[..], inside.as_bytes()].concat();
    let (out, urls) = run(("text/html", bom), Vec::new());
    assert_eq!((titles(out), urls.len()), (vec!["Привет".to_string()], 1));
    let (out, urls) = run((UTF8, cp1251(inside)), Vec::new());
    assert_eq!((titles(out), urls.len()), (vec!["Привет".to_string()], 1));
    let (out, urls) = run(
        ("text/html", inside.as_bytes().to_vec()),
        "<html><body><div class=\"error\">Неверный пароль</div></body></html>".as_bytes().to_vec(),
    );
    assert_eq!(out.map(|_| ()).unwrap_err().to_string(), "login failed: Неверный пароль");
    assert!(urls.len() >= 2 && urls[1].ends_with("login.php"), "{urls:?}");
}

/// rintornet reads `categorydesc` from the page, and three of its mappings carry a comma
/// (`verify/EXPLAINED.toml` `category-desc-with-comma`): each keeps its mapped category, where
/// Prowlarr 3.1 splits the description and loses it.
#[test]
fn rintornet_description_with_a_comma_keeps_its_category() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/indexers/definitions/v11/rintornet.yml");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e} (run rig/fetch.sh)"));
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}"));
    let site = def.definition.links[0].clone();
    let descs = [
        ("Ретро Порно, Классика | Retro Porn, Classic", 100_023),
        ("Женское Доминирование, Страпон | Femdom, StrapOn", 100_021),
        ("БДСМ, Фистинг, Дилдо | BDSM, Fisting, Dildo", 100_017),
    ];
    let rows: String = descs
        .iter()
        .enumerate()
        .map(|(i, (desc, _))| format!("<div class=\"entry\"><div class=\"entry__title\"><h3><a href=\"/{i}.html\">Release {i}</a></h3></div><div class=\"entry__info\"><span><a href=\"/c\">{desc}</a></span></div><div class=\"entry_content\"><a class=\"entry__content-image\"><img src=\"/{i}.jpg\"></a></div></div>"))
        .collect();
    let page = format!("<html><body>{rows}</body></html>");
    let config = Config::new(&def.definition, &site);
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    let out = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock), |_| Response {
        status: 200,
        headers: Vec::new(),
        body: page.as_bytes().to_vec(),
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let got: Vec<(String, Vec<u32>)> =
        out.releases.iter().map(|r| (r.title().to_string(), r.categories().to_vec())).collect();
    let want: Vec<(String, Vec<u32>)> =
        descs.iter().enumerate().map(|(i, (_, custom))| (format!("Release {i}"), vec![6000, *custom])).collect();
    assert_eq!(got, want);
}

/// The fields `title` joins, each optional with `NONE` for nothing found, then [`BASE`]. A
/// selector ending `@name` reads that attribute.
fn probe_fields(selectors: &[&str]) -> String {
    let mut fields = String::new();
    for (i, sel) in selectors.iter().enumerate() {
        let (sel, attribute) =
            sel.split_once('@').map_or((*sel, String::new()), |(s, a)| (s, format!("      attribute: {a}\n")));
        fields += &format!(
            "    _f{i}:\n      selector: \"{}\"\n{attribute}      optional: true\n      default: NONE\n",
            sel.replace('"', "\\\"")
        );
    }
    let joined: Vec<String> = (0..selectors.len()).map(|i| format!("{{{{ .Result._f{i} }}}}")).collect();
    format!("{fields}    title:\n      text: \"{}\"\n{BASE}", joined.join("|"))
}

/// A `<template shadowrootmode>` on an element that may host a shadow root is kept out of the
/// tree with its contents: its next sibling is the host's first child, and the host's text
/// leaves it out, as Prowlarr 3.1 (golden `search/probedomshadow-rss.json`). A plain template,
/// one on an element that may not host one (a `td`) and a second one on the same host stay
/// children, their contents out of reach as before.
#[test]
fn a_declarative_shadow_root_is_out_of_the_tree() {
    let fields = probe_fields(&[
        "div.s > i:first-child",
        "div.s > template + i",
        "div.s b",
        "div.s",
        "div.t > i:first-child",
        "div.t",
        "td.c > i:first-child",
        "div.c > template + i",
        "span.d > i:first-child",
    ]);
    let def = compile(&fields, "    selector: tr");
    let row = "<tr><td><div class=\"s\"><template shadowrootmode=\"open\"><b>x</b></template><i>y</i></div>\
               <div class=\"t\"><template><b>u</b></template><i>v</i></div></td>\
               <td class=\"c\"><template shadowrootmode=\"closed\">w</template><i>c</i></td>\
               <td><div class=\"c\"><template shadowrootmode=\"open\"></template><template shadowrootmode=\"open\"></template><i>z</i></div>\
               <span class=\"d\"><template shadowrootmode=\"CLOSED\">q</template><i>d</i></span></td></tr>";
    assert_eq!(titles(&def, &page(row)), ["y|NONE|NONE|y|NONE|v|NONE|z|d"]);
}

/// An `xmp` inside a `select` is inserted, its content raw text, as Prowlarr 3.1 (golden
/// `search/probedomxmp-rss.json`); the HTML standard ignores the tag there.
#[test]
fn an_xmp_inside_a_select_keeps_its_content_as_text() {
    let def = compile(&probe_fields(&["td xmp", "td select b", "td select", "td > i"]), "    selector: tr");
    assert_eq!(
        titles(&def, &page("<tr><td><select><xmp><b>x</b></xmp></select><i>after</i></td></tr>")),
        ["<b>x</b>|NONE|<b>x</b>|after"]
    );
}

/// `:contains()` on an XML path sees text written as CDATA, as the field's text does, also split
/// between CDATA and plain text (`verify/EXPLAINED.toml` `contains-cdata`: Prowlarr 3.1 does not).
#[test]
fn contains_sees_cdata_text() {
    let fields = "    _c:\n      selector: \"t:contains(\\\"720p\\\")\"\n      optional: true\n      default: NONE\n    _k:\n      selector: t\n      case:\n        \":contains(\\\"720p\\\")\": hd\n        \"*\": sd\n    title:\n      text: \"{{ .Result._c }}|{{ .Result._k }}\"\n";
    let text = format!(
        "---\nid: t\nname: t\ndescription: t\nlanguage: en-US\ntype: public\nencoding: UTF-8\nlinks:\n  - {SITE}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\
         settings: []\nsearch:\n  paths:\n    - path: browse.php\n      response:\n        type: xml\n  rows:\n    selector: \"rss > channel > item\"\n  fields:\n{fields}{BASE}"
    );
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}\n{text}"));
    let feed = "<?xml version=\"1.0\"?><rss><channel><item><t><![CDATA[a 720p]]></t></item><item><t>b <![CDATA[72]]>0p</t></item><item><t><![CDATA[c 1080p]]></t></item></channel></rss>";
    assert_eq!(titles(&def, feed), ["a 720p|hd", "b 720p|hd", "NONE|sd"]);
}

/// Once 512 elements are open, a new element goes beside the current node, not inside it, as
/// Prowlarr 3.1 (golden `search/probedomdeep-rss.json`): with `html`, `body`, `table`, `tbody`,
/// `tr` and `td` open, `#d506` is the 512th, and every element after it is its sibling. Text
/// still goes into its element.
#[test]
fn nothing_nests_deeper_than_512() {
    let divs: String = (1..=600).map(|k| format!("<div id=\"d{k}\">")).collect();
    let row = format!("<tr><td>{divs}<span>bottom</span>{}<i>after</i></td></tr>", "</div>".repeat(600));
    let fields = probe_fields(&[
        "td span",
        "div:has(> span)@id",
        "div:has(> #d600)@id",
        "td > i",
        "#d504 > div@id",
        "#d505 > div@id",
        "#d506 > div@id",
        "#d507 > div@id",
    ]);
    let def = compile(&fields, "    selector: tr");
    assert_eq!(titles(&def, &page(&row)), ["bottom|d505|d505|after|d505|d506|NONE|NONE"]);
}
