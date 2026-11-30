//! The JSON search flow end to end, without a network: requests are compared as values and
//! responses are fed by hand.

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step, run_blocking};

const NOW: Timestamp = Timestamp(1_731_000_000);

fn clock() -> Clock<'static> {
    Clock { now: NOW, zone: &UTC }
}

fn bench() -> CompiledDefinition {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchjson.yml")).expect("bench definition");
    CompiledDefinition::compile(&text).expect("bench definition compiles")
}

const SITE: &str = "http://127.0.0.1:18100/site/benchjson/";

/// Two rows in the shape `dredgr-mock` serves.
const BENCH_PAGE: &str = r#"{"data":[
 {"id":1,"name":"Mock.Release.0001.S01E01.1080p.WEB-DL.DDP5.1.H.264-MOCK","size":1500000000,"seeders":11,"leechers":3,"completed":7,
  "created_unix":1730999000,"category_id":1,"info_hash":"aabbccddeeff00112233445566778899aabbccdd","freeleech":0,"uploader":"mockuser1","type":"WEB-DL","resolution":"1080p"},
 {"id":5,"name":"Mock.Release.0005.S01E05.1080p.WEB-DL.DDP5.1.H.264-MOCK","size":2000000000,"seeders":159,"leechers":55,"completed":411,
  "created_unix":1730000000,"category_id":2,"info_hash":"00112233445566778899aabbccddeeff00112233","freeleech":1,"uploader":"mockuser5","type":"WEB-DL","resolution":"1080p"}
],"total":2}"#;

fn ok(body: &str) -> Response {
    Response { status: 200, headers: Vec::new(), body: body.as_bytes().to_vec() }
}

/// Run a search, answering every request with `body`; return the requests and the outcome.
fn run(def: &CompiledDefinition, config: &Config, query: &Query, body: &str) -> (Vec<Request>, Result<Outcome, SearchError>) {
    let mut sent = Vec::new();
    let outcome = run_blocking(def.search(config, &mut Session::new(), query, clock()), |req| {
        sent.push(req.clone());
        ok(body)
    });
    (sent, outcome)
}

fn q(text: &str) -> Query {
    Query { q: Some(text.into()), ..Query::default() }
}

/// `.Today.Year` is the search's local year, as a few definitions' inputs send it when the search
/// has no keywords (written out only when a template reads it, D-421).
#[test]
fn today_year_in_an_input() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchjson.yml")).expect("bench definition");
    let text = text.replace(r#"q: "{{ .Keywords }}""#, r#"q: "{{ if .Keywords }}{{ .Keywords }}{{ else }}{{ .Today.Year }}{{ end }}""#);
    let def = CompiledDefinition::compile(&text).expect("compiles");
    let config = Config::new(&def.definition, SITE);
    let (sent, _) = run(&def, &config, &Query::default(), BENCH_PAGE);
    assert_eq!(sent[0].url, format!("{SITE}api/torrents?q=2024"), "NOW is in 2024");
    let (sent, _) = run(&def, &config, &q("x"), BENCH_PAGE);
    assert_eq!(sent[0].url, format!("{SITE}api/torrents?q=x"));
}

/// A search with a parameter the definition's mode does not declare is answered with no
/// releases and no request; an empty one does not count.
#[test]
fn an_undeclared_parameter_asks_nothing() {
    let def = bench();
    let config = Config::new(&def.definition, SITE);
    let movie = |imdbid: &str| Query { kind: SearchType::Movie, q: Some("x".into()), imdbid: Some(imdbid.into()), ..Query::default() };
    let (sent, outcome) = run(&def, &config, &movie("tt0111161"), BENCH_PAGE);
    assert!(sent.is_empty());
    assert!(outcome.expect("answered").releases.is_empty());
    let (sent, outcome) = run(&def, &config, &movie(" "), BENCH_PAGE);
    assert_eq!(sent.len(), 1);
    assert_eq!(outcome.expect("searched").releases.len(), 2);
}

#[test]
fn bench_rss_and_keyword_requests() {
    let def = bench();
    let config = Config::new(&def.definition, SITE);
    let (sent, _) = run(&def, &config, &Query::default(), BENCH_PAGE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, Method::Get);
    assert_eq!(sent[0].url, format!("{SITE}api/torrents"), "an empty search term is left out (observed in Prowlarr)");
    assert!(sent[0].headers.is_empty() && sent[0].body.is_none());

    let (sent, _) = run(&def, &config, &q("hello world"), BENCH_PAGE);
    assert_eq!(sent[0].url, format!("{SITE}api/torrents?q=hello+world"), "spaces go upstream as + (observed)");
}

#[test]
fn bench_rows_become_releases() {
    let def = bench();
    let config = Config::new(&def.definition, SITE);
    let (_, outcome) = run(&def, &config, &Query::default(), BENCH_PAGE);
    let outcome = outcome.expect("search succeeds");
    let r = &outcome.releases.to_vec();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].title, "Mock.Release.0001.S01E01.1080p.WEB-DL.DDP5.1.H.264-MOCK");
    assert_eq!(r[0].download.as_deref(), Some(&*format!("{SITE}download/1.torrent")));
    assert_eq!(r[0].details.as_deref(), Some(&*format!("{SITE}details/1")));
    assert_eq!(r[0].infohash.as_deref(), Some("aabbccddeeff00112233445566778899aabbccdd"));
    assert_eq!(r[0].categories, [2000, 100_001]);
    assert_eq!(r[1].categories, [5000, 100_002]);
    assert_eq!((r[0].size, r[0].seeders, r[0].leechers, r[0].grabs), (Some(1_500_000_000), Some(11), Some(3), Some(7)));
    assert_eq!(r[0].peers(), Some(14));
    assert_eq!(r[0].published, Timestamp(1_730_999_000));
    assert_eq!((r[0].download_volume_factor, r[1].download_volume_factor), (Some(1.0), Some(0.0)), "case maps freeleech 0/1 to 1/0");
    assert_eq!(r[0].upload_volume_factor, Some(1.0));
}

#[test]
fn failures_are_typed() {
    let def = bench();
    let config = Config::new(&def.definition, SITE);
    let fail = |resp: Response| run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| resp.clone()).unwrap_err();
    assert_eq!(fail(Response { status: 500, headers: Vec::new(), body: Vec::new() }), SearchError::Status(500));
    assert!(matches!(fail(ok("<html>not json</html>")), SearchError::Response(m) if m.starts_with("not JSON")));
    assert!(matches!(fail(ok(r#"{"error":"x"}"#)), SearchError::Response(m) if m.contains("found nothing")));
    let empty = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(r#"{"data":[]}"#)).unwrap();
    assert!(empty.releases.is_empty());
}

#[test]
fn steps_are_explicit() {
    let def = bench();
    let config = Config::new(&def.definition, SITE);
    let mut session = Session::new();
    let query = Query::default();
    let mut run = def.search(&config, &mut session, &query, clock());
    let Step::Request(req) = run.step() else { panic!("first step is a request") };
    assert!(req.url.ends_with("api/torrents"));
    run.feed(ok(BENCH_PAGE));
    let Step::Done(Ok(outcome)) = run.step() else { panic!("then done") };
    assert_eq!(outcome.releases.len(), 2);
}

/// Exercises the rest of the JSON flow: settings, keyword filters, `$raw`, path categories,
/// headers, rows with an attribute and `multiple`, the `..` parent, count, optional and default,
/// templated selectors, append, andmatch.
const RICH: &str = r#"---
id: rich
name: Rich
description: "Test definition"
language: en-US
type: public
encoding: UTF-8
links:
  - https://rich.invalid/
caps:
  categorymappings:
    - {id: 10, cat: Movies/HD, desc: "HD", default: true}
    - {id: 20, cat: TV/SD, desc: "SD TV"}
    - {id: 30, cat: XXX, desc: "Adult"}
  modes:
    search: [q]
    tv-search: [q, season, ep, imdbid]
settings:
  - name: apikey
    type: text
    label: Key
  - name: freeleech
    type: checkbox
    label: Free only
    default: false
search:
  paths:
    - path: "api/{{ if .Keywords }}search{{ else }}latest{{ end }}"
      categories: ["!", 30]
      response:
        type: json
    - path: api/adult
      categories: [30]
      inputs:
        adult: 1
      response:
        type: json
  headers:
    Authorization: ["Bearer {{ .Config.apikey }}"]
  inputs:
    $raw: "{{ range .Categories }}&cat[]={{.}}{{end}}"
    q: "{{ .Keywords }}"
    imdb: "{{ .Query.IMDBIDShort }}"
    free: "{{ if .Config.freeleech }}1{{ else }}{{ end }}"
  keywordsfilters:
    - name: re_replace
      args: ["\\.", " "]
  rows:
    selector: "results{{ if .Config.freeleech }}:has(free){{ else }}{{ end }}"
    attribute: torrents
    multiple: true
    count:
      selector: total
  fields:
    _name:
      selector: ..name
    _q:
      selector: quality
      optional: true
      default: "SD"
    title:
      text: "{{ .Result._name }} {{ .Result._q }}"
    title|append:
      text: "-X"
    category:
      selector: ..cat
    download:
      selector: link
    size:
      selector: size
    seeders:
      selector: seeds
      optional: true
    date:
      selector: added
      filters:
        - name: append
          args: " +00:00"
        - name: dateparse
          args: "MM/dd/yyyy HH:mm:ss zzz"
    imdbid:
      selector: ..imdb
      optional: true
"#;

const RICH_PAGE: &str = r#"{"total": 2, "results": [
  {"name": "Movie A", "cat": 10, "imdb": "https://www.imdb.com/title/tt0133093/", "free": true,
   "torrents": [{"quality": "1080p", "link": "/dl/1", "size": "1.5 GB", "seeds": "1,024", "added": "2024-11-07T10:00:00Z"},
                {"link": "/dl/2", "size": "700 MB", "added": "2024-11-06T10:00:00Z"}]},
  {"name": "Show B", "cat": 20,
   "torrents": [{"quality": "720p", "link": "https://cdn.invalid/3", "size": 100, "added": "2024-11-05T10:00:00Z"}]}
]}"#;

fn rich() -> (CompiledDefinition, Config) {
    let def = CompiledDefinition::compile(RICH).unwrap_or_else(|d| panic!("{d:#?}"));
    let mut config = Config::new(&def.definition, "https://rich.invalid/");
    config.set("apikey", "k3y");
    (def, config)
}

#[test]
fn rich_requests() {
    let (def, mut config) = rich();
    let (sent, _) = run(&def, &config, &Query::default(), RICH_PAGE);
    assert_eq!(sent.len(), 1, "the adult path is not selected for the default categories");
    assert_eq!(sent[0].url, "https://rich.invalid/api/latest?cat[]=10");
    assert_eq!(sent[0].headers, [("Authorization".to_string(), "Bearer k3y".to_string())]);

    let query = Query { kind: SearchType::Tv, q: Some("The.Show".into()), season: Some("1".into()), ep: Some("2".into()), imdbid: Some("tt0944947".into()), categories: vec![5000, 6000], ..Query::default() };
    config.set("freeleech", "true");
    // RICH_PAGE holds no free release in these categories: a page that adds no releases ends the
    // search before the second path (observed in Prowlarr, D-104).
    let (sent, _) = run(&def, &config, &query, RICH_PAGE);
    assert_eq!(sent.len(), 1, "the first page added nothing");
    let free_show = r#"{"total": 1, "results": [{"name": "Show C", "cat": 20, "free": true,
      "torrents": [{"link": "/dl/3", "size": "1 GB", "added": "11/07/2024 10:00:00"}]}]}"#;
    let (sent, outcome) = run(&def, &config, &query, free_show);
    assert_eq!(outcome.expect("the free show is read").releases.len(), 1, "the same release from both paths is kept once");
    assert_eq!(sent.len(), 2, "both paths: one category is adult, one is not");
    assert_eq!(sent[0].url, "https://rich.invalid/api/search?cat[]=20&cat[]=30&q=The+Show+S01E02&imdb=0944947&free=1");
    // A path with a category list sees only its own categories in `.Categories` (observed in
    // Prowlarr, D-104); the negated list of the first path keeps both (not observed yet).
    assert_eq!(sent[1].url, "https://rich.invalid/api/adult?cat[]=30&q=The+Show+S01E02&imdb=0944947&free=1&adult=1");
}

#[test]
fn rich_rows() {
    let (def, config) = rich();
    let outcome = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(RICH_PAGE)).unwrap();
    let r = &outcome.releases.to_vec();
    assert_eq!(r.len(), 3);
    assert_eq!(r[0].title, "Movie A 1080p-X");
    assert_eq!(r[1].title, "Movie A SD-X", "a missing optional field takes its default");
    assert_eq!(r[2].title, "Show B 720p-X");
    assert_eq!(r[0].download.as_deref(), Some("https://rich.invalid/dl/1"));
    assert_eq!(r[2].download.as_deref(), Some("https://cdn.invalid/3"));
    assert_eq!(r[0].categories, [2040, 100_010]);
    assert_eq!(r[2].categories, [5030, 100_020]);
    assert_eq!((r[0].size, r[1].size, r[2].size), (Some(1_610_612_736), Some(734_003_200), Some(100)));
    assert_eq!((r[0].seeders, r[1].seeders), (Some(1024), None));
    assert_eq!(r[0].imdb, Some(133_093));
    assert_eq!(r[2].imdb, None);
    // Newtonsoft turns the ISO string into `11/07/2024 10:00:00`, which the format reads.
    assert_eq!(r[0].published, Timestamp(1_730_973_600));

    // The templated rows selector: with freeleech set only rows that have `free` are kept.
    let mut free = config.clone();
    free.set("freeleech", "true");
    let outcome = run_blocking(def.search(&free, &mut Session::new(), &Query::default(), clock()), |_| ok(RICH_PAGE)).unwrap();
    assert_eq!(outcome.releases.len(), 2);

    let zero = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(r#"{"total": 0}"#)).unwrap();
    assert!(zero.releases.is_empty(), "a count of 0 means no results even without rows");
}

/// P11, D-286: Prowlarr fails the whole search when one row's field that is not optional finds
/// nothing; dredgr leaves that row out and answers the others, saying how many it left out and
/// why the first. A page none of whose rows can be read still fails the search, with the first
/// row's reason (what Prowlarr says).
#[test]
fn a_bad_row_is_left_out_and_a_page_of_only_bad_rows_fails() {
    let (def, config) = rich();
    let page = r#"{"total": 3, "results": [{"name": "X", "cat": 10, "torrents": [{"link": "/dl/7", "size": 1}, {"link": "/dl/8", "size": 1, "added": "2024-11-05T10:00:00Z"}, {"link": "/dl/9", "size": 1}]}]}"#;
    let out = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(page)).unwrap();
    let r = out.releases.to_vec();
    assert_eq!(r.iter().map(|r| r.download.as_deref()).collect::<Vec<_>>(), [Some("https://rich.invalid/dl/8")]);
    assert_eq!(r[0].published, Timestamp(1_730_800_800));
    let unread = out.unread.expect("rows left out");
    assert_eq!(unread.rows, 2);
    assert!(unread.first.starts_with("row 0: ") && unread.first.contains("field date"), "{unread:?}");

    let bad = r#"{"total": 2, "results": [{"name": "X", "cat": 10, "torrents": [{"link": "/dl/8", "size": 1}, {"link": "/dl/9", "size": 1}]}]}"#;
    let err = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(bad)).unwrap_err();
    assert!(matches!(&err, SearchError::Row(m) if m.starts_with("row 0: ") && m.contains("field date")), "{err:?}");

    let good = run_blocking(def.search(&config, &mut Session::new(), &Query::default(), clock()), |_| ok(RICH_PAGE)).unwrap();
    assert_eq!(good.unread, None);
}

#[test]
fn andmatch_keeps_rows_with_every_word() {
    let text = RICH.replace("    count:\n      selector: total\n", "    count:\n      selector: total\n    filters:\n      - name: andmatch\n");
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}"));
    let config = Config::new(&def.definition, "https://rich.invalid/");
    let outcome = run_blocking(def.search(&config, &mut Session::new(), &q("movie 1080P"), clock()), |_| ok(RICH_PAGE)).unwrap();
    let titles: Vec<&str> = outcome.releases.iter().map(|r| r.title()).collect();
    assert_eq!(titles, ["Movie A 1080p-X"]);
}

#[test]
fn unsupported_definitions_make_no_request() {
    // A captcha of a type no upstream definition has (D-128: only `image` is probed).
    let login = "login:\n  path: login.php\n  method: form\n  captcha:\n    type: recaptcha\n    selector: img.captcha\n    input: code\n  inputs:\n    user: x\n";
    let text = RICH.replace("search:\n  paths:", &format!("{login}search:\n  paths:"));
    let def = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{d:#?}"));
    let config = Config::new(&def.definition, "https://rich.invalid/");
    let mut session = Session::new();
    let query = Query::default();
    let mut run = def.search(&config, &mut session, &query, clock());
    match run.step() {
        Step::Done(Err(SearchError::Unsupported(what))) => assert_eq!(what, "login.captcha of type `recaptcha` on a `form` login"),
        other => panic!("expected an unsupported error first, got {other:?}"),
    }
}

/// A search path with `followredirect`: the redirect is followed with the request's headers,
/// relative to the request's URL, before the answer is read; a fifth redirect fails the search
/// (D-105: Prowlarr asked a self-redirecting `/login` four times, then failed).
#[test]
fn followredirect_paths_follow_up_to_four_redirects() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchjson.yml"))
        .expect("bench definition")
        .replace("    - path: api/torrents\n", "    - path: api/torrents\n      followredirect: true\n");
    let def = CompiledDefinition::compile(&text).expect("compiles");
    assert!(def.definition.search.paths[0].follow_redirect, "the edit reached the path");
    let config = Config::new(&def.definition, SITE);
    let redirect = |to: &str| Response { status: 302, headers: vec![("Location".into(), to.into())], body: Vec::new() };

    let mut sent = Vec::new();
    let outcome = run_blocking(def.search(&config, &mut Session::new(), &q("x"), clock()), |req| {
        sent.push(req.clone());
        if sent.len() == 1 { redirect("moved?q=x") } else { ok(BENCH_PAGE) }
    });
    assert_eq!(outcome.expect("search succeeds").releases.to_vec().len(), 2);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].url, format!("{SITE}api/moved?q=x"));
    assert_eq!((sent[1].method, &sent[1].headers), (Method::Get, &sent[0].headers));

    let mut asked = 0;
    let outcome = run_blocking(def.search(&config, &mut Session::new(), &q("x"), clock()), |_| {
        asked += 1;
        redirect("/login")
    });
    assert!(matches!(outcome, Err(SearchError::Redirects(_))), "{outcome:?}");
    assert_eq!(asked, 5, "the request and four redirects");
}

fn answer(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Response {
    Response { status, headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: body.to_vec() }
}

/// A captcha login (D-128) on the rig's probe definition: the captcha is fetched and kept with its
/// page and cookies, the live cookies untouched; an unanswered one is never submitted, the next
/// login fetches the page again instead (dredgr's rule, `verify/EXPLAINED.toml`); once answered,
/// the next login submits the kept page's form with the answer and the page's cookies, without
/// asking for the page again.
#[test]
fn captcha_logins() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrlogincaptcha.yml")).expect("probe definition");
    let def = CompiledDefinition::compile(&text).expect("compiles");
    assert_eq!(def.unsupported(), None);
    let site = "http://127.0.0.1:18100/site/logincaptcha/";
    let mut config = Config::new(&def.definition, site);
    config.set("username", "bob");
    config.set("password", "s3cret");
    let form = b"<form id=\"loginform\" action=\"takelogin.php\"><input name=\"csrf\" value=\"t\"><input name=\"code\"><img class=\"captcha\" src=\"cap.php?id=1\"></form>";
    let gif = b"GIF89a-image";
    let mut session = Session::from_cookies(vec![("live".into(), "1".into())]);

    let mut sent = Vec::new();
    let outcome = run_blocking(def.captcha(&config, &mut session, clock()), |req| {
        sent.push(req.clone());
        match sent.len() {
            1 => answer(200, &[("Set-Cookie", "pre=1")], form),
            _ => answer(200, &[("Content-Type", "image/gif"), ("Set-Cookie", "capsess=c7")], gif),
        }
    });
    assert!(outcome.is_ok(), "{outcome:?}");
    let urls: Vec<&str> = sent.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, [format!("{site}login.php"), format!("{site}cap.php?id=1")]);
    assert!(sent[1].headers.contains(&("Cookie".into(), "pre=1".into())), "{:?}", sent[1].headers);
    assert_eq!(session.cookies(), [("live".to_string(), "1".to_string())]);
    let image = session.captcha().expect("a captcha kept");
    assert_eq!((image.content_type.as_str(), image.data.as_slice()), ("image/gif", &gif[..]));

    // Logged out and no answer yet: no login is submitted; the login page is asked again and its
    // new captcha kept in place of the old one.
    let query = Query::default();
    let gif2 = b"GIF89a-second";
    let mut sent = Vec::new();
    let outcome = run_blocking(def.search(&config, &mut session, &query, clock()), |req| {
        sent.push(req.clone());
        match sent.len() {
            1 => answer(302, &[("Location", "login.php")], b""),
            2 => answer(200, &[("Set-Cookie", "pre=1")], form),
            _ => answer(200, &[("Content-Type", "image/gif"), ("Set-Cookie", "capsess=c7")], gif2),
        }
    });
    assert!(matches!(outcome, Err(SearchError::Login(dredgr_engine::login::LoginError::Captcha))), "{outcome:?}");
    let urls: Vec<&str> = sent.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, [format!("{site}api/torrents"), format!("{site}login.php"), format!("{site}cap.php?id=1")]);
    assert_eq!(session.captcha().map(|c| c.data.as_slice()), Some(&gif2[..]), "the new captcha waits");

    // Still unanswered, and the site no longer shows a captcha: an ordinary login.
    let mut unanswered = session.clone();
    let plain = b"<form id=\"loginform\" action=\"takelogin.php\"><input name=\"csrf\" value=\"t\"></form>";
    let mut sent = Vec::new();
    let outcome = run_blocking(def.search(&config, &mut unanswered, &query, clock()), |req| {
        sent.push(req.clone());
        match sent.len() {
            1 => answer(302, &[("Location", "login.php")], b""),
            2 => answer(200, &[], plain),
            3 => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=good")], b""),
            4 => answer(200, &[], b"<a href=\"logout.php\">Logout</a>"),
            _ => answer(200, &[("Content-Type", "application/json")], b"{\"data\":[]}"),
        }
    });
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(sent[2].body.as_deref(), Some("csrf=t&username=bob&password=s3cret&keeplogged=1"));
    assert!(unanswered.captcha().is_none());

    assert!(session.answer_captcha("AB12"));
    assert!(session.captcha().is_none());
    let mut sent = Vec::new();
    let outcome = run_blocking(def.search(&config, &mut session, &query, clock()), |req| {
        sent.push(req.clone());
        match sent.len() {
            1 => answer(302, &[("Location", "login.php")], b""),
            2 => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=good")], b""),
            3 => answer(200, &[], b"<a href=\"logout.php\">Logout</a>"),
            _ => answer(200, &[("Content-Type", "application/json")], b"{\"data\":[]}"),
        }
    });
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(sent[1].url, format!("{site}takelogin.php"));
    assert_eq!(sent[1].body.as_deref(), Some("csrf=t&code=AB12&username=bob&password=s3cret&keeplogged=1"));
    assert!(sent[1].headers.contains(&("Cookie".into(), "pre=1; capsess=c7".into())), "{:?}", sent[1].headers);
    assert_eq!(sent.len(), 4);
    assert!(session.take_pending().is_none(), "the kept page was used up");
    assert!(!session.answer_captcha("late"), "no captcha to answer");
}

/// A grab (D-145) on the rig's `dredgrloginhtml`: redirects are followed, each `Location`
/// relative to the last URL; the session's cookies and the definition's headers go only to the
/// site's own host, and cookies another host sets are not kept; a redirect to a magnet link ends
/// the grab with it; a 404 fails it without a login; a grab the site turns away (a redirect to
/// its login page) logs in once and asks again, as Prowlarr does not (`cargo xtask login grab-`).
#[test]
fn grabs_follow_redirects_and_log_in_once_when_turned_away() {
    use dredgr_engine::search::Grabbed;
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrloginhtml.yml")).expect("probe definition");
    let def = CompiledDefinition::compile(&text).expect("compiles");
    let site = "http://127.0.0.1:18100/site/loginhtml/";
    let mut config = Config::new(&def.definition, site);
    config.set("username", "alice");
    config.set("password", "pw");
    const TORRENT: &[u8] = b"d8:announce23:http://tracker.invalid/4:infod6:lengthi1e4:name4:file12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    let cookie = |r: &Request| r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.clone());
    let grab = |session: &mut Session, link: &str, site_answer: &mut dyn FnMut(&Request) -> Response| -> (Vec<Request>, Result<Outcome, SearchError>) {
        let mut sent = Vec::new();
        let outcome = run_blocking(def.grab(&config, session, link, clock()), |req| {
            sent.push(req.clone());
            site_answer(req)
        });
        (sent, outcome)
    };
    let file = |o: &Result<Outcome, SearchError>| matches!(o, Ok(Outcome { grabbed: Some(Grabbed::File(r)), .. }) if r.body == TORRENT);

    // Redirects: relative to the last URL, then to another host without the session.
    let mut session = Session::new();
    session.absorb(&[("Set-Cookie".into(), "sid=1; path=/".into())]);
    let (sent, outcome) = grab(&mut session, &format!("{site}a/b.php?id=1"), &mut |req| match req.url.as_str() {
        u if u.ends_with("a/b.php?id=1") => answer(302, &[("Location", "c/d.php")], b""),
        u if u.ends_with("a/c/d.php") => answer(302, &[("Location", "e.torrent")], b""),
        u if u.ends_with("a/c/e.torrent") => answer(302, &[("Location", "http://cdn.invalid/f.torrent")], b""),
        _ => answer(200, &[("Content-Type", "application/x-bittorrent"), ("Set-Cookie", "cdn=1")], TORRENT),
    });
    assert!(file(&outcome), "{outcome:?}");
    let urls: Vec<&str> = sent.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, [format!("{site}a/b.php?id=1").as_str(), &format!("{site}a/c/d.php"), &format!("{site}a/c/e.torrent"), "http://cdn.invalid/f.torrent"]);
    assert_eq!(sent.iter().map(cookie).collect::<Vec<_>>(), [Some("sid=1".to_string()), Some("sid=1".into()), Some("sid=1".into()), None]);
    assert_eq!(session.header().as_deref(), Some("sid=1"), "the other host's cookie is not kept");

    // A magnet link.
    let (_, outcome) = grab(&mut session, &format!("{site}download.php?id=2"), &mut |_| answer(302, &[("Location", "magnet:?xt=urn:btih:abc")], b""));
    assert!(matches!(&outcome, Ok(Outcome { grabbed: Some(Grabbed::Magnet(m)), .. }) if m == "magnet:?xt=urn:btih:abc"), "{outcome:?}");

    // Not found: no login.
    let (sent, outcome) = grab(&mut session, &format!("{site}download.php?id=3"), &mut |_| answer(404, &[], b"no such torrent"));
    assert_eq!((sent.len(), &outcome), (1, &Err(SearchError::Status(404))));

    // The session ended: the link redirects to the login page; one login, then the file.
    let (sent, outcome) = grab(&mut session, &format!("{site}download.php?id=4"), &mut |req| match req.url.rsplit('/').next().unwrap_or("") {
        "takelogin.php" => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=2; path=/")], b""),
        "welcome.php" => answer(200, &[("Content-Type", "text/html")], b"<a href=\"logout.php\">Logout</a>"),
        "download.php?id=4" if cookie(req).as_deref() == Some("sid=2") => answer(200, &[], TORRENT),
        "download.php?id=4" => answer(302, &[("Location", "login.php?returnto=%2Fdownload.php")], b""),
        _ => answer(200, &[("Content-Type", "text/html")], b"<form id=\"login\"></form>"),
    });
    assert!(file(&outcome), "{outcome:?}");
    let paths: Vec<&str> = sent.iter().map(|r| r.url.rsplit('/').next().unwrap_or("")).collect();
    assert_eq!(paths, ["download.php?id=4", "login.php?returnto=%2Fdownload.php", "takelogin.php", "welcome.php", "download.php?id=4"]);

    // Still turned away after the login: the grab fails.
    let (sent, outcome) = grab(&mut session, &format!("{site}download.php?id=5"), &mut |req| match req.url.rsplit('/').next().unwrap_or("") {
        "takelogin.php" => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=3; path=/")], b""),
        "welcome.php" => answer(200, &[("Content-Type", "text/html")], b"<a href=\"logout.php\">Logout</a>"),
        _ => answer(403, &[], b"no"),
    });
    assert_eq!(outcome, Err(SearchError::LoggedOut(403)));
    assert_eq!(sent.len(), 4, "the link, the login (two requests), the link again");
}

/// A download block on a login site (DL-b, D-202, `rig/defs/dredgrdllogin.yml`): the block's
/// requests carry the session, the cookies its own answers set go nowhere (observed, `dl-login`);
/// when the page shows the session ended, one login and the block again from `before` (dredgr's
/// rule; Prowlarr fails the grab, `dl-login-away-*`); a page that shows the session and has no
/// link fails without a login.
#[test]
fn a_download_block_on_a_login_site_logs_in_once_when_turned_away() {
    use dredgr_engine::search::Grabbed;
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrdllogin.yml")).expect("probe definition");
    let def = CompiledDefinition::compile(&text).expect("compiles");
    let site = "http://127.0.0.1:18100/site/dllogin/";
    let mut config = Config::new(&def.definition, site);
    config.set("username", "alice");
    config.set("password", "pw");
    const TORRENT: &[u8] = b"d8:announce23:http://tracker.invalid/4:infod6:lengthi1e4:name4:file12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    let cookie = |r: &Request| r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.clone());
    let link = format!("{site}details.php?id=1&hit=1");
    let html = ("Content-Type", "text/html");
    // The site: `good` is the session it takes; the block's answers set cookies of their own.
    let site_of = |good: &'static str, logout_link: bool| {
        move |req: &Request| -> Response {
            let ok = cookie(req).is_some_and(|c| c.split("; ").any(|c| c == good));
            let path = req.url.rsplit('/').next().unwrap_or("");
            match path {
                "takelogin.php" => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=2; path=/")], b""),
                "welcome.php" => answer(200, &[html], b"<a href=\"logout.php\">Logout</a>"),
                p if p.starts_with("login.php") => answer(200, &[html], b"<form id=\"loginform\"></form>"),
                _ if !ok => answer(302, &[("Location", "login.php?returnto=%2Findex.php")], b""),
                "thanks.php" => answer(200, &[html, ("Set-Cookie", "thx=1; path=/")], b"<html><body>Thanks!</body></html>"),
                "details.php?id=1&hit=1" if logout_link => answer(200, &[html], b"<html><body><a href=\"logout.php\">Logout</a></body></html>"),
                "details.php?id=1&hit=1" => answer(200, &[html, ("Set-Cookie", "dlc=1; path=/")], b"<html><body><a class=\"primary\" href=\"get.php?id=1\">Get</a></body></html>"),
                "get.php?id=1" => answer(200, &[("Content-Type", "application/x-bittorrent")], TORRENT),
                _ => answer(404, &[], b""),
            }
        }
    };
    let grab = |session: &mut Session, site_answer: &dyn Fn(&Request) -> Response| -> (Vec<Request>, Result<Outcome, SearchError>) {
        let mut sent = Vec::new();
        let outcome = run_blocking(def.grab(&config, session, &link, clock()), |req| {
            sent.push(req.clone());
            site_answer(req)
        });
        (sent, outcome)
    };
    let file = |o: &Result<Outcome, SearchError>| matches!(o, Ok(Outcome { grabbed: Some(Grabbed::File(r)), .. }) if r.body == TORRENT);
    let paths = |sent: &[Request]| sent.iter().map(|r| format!("{:?} {}", r.method, r.url.rsplit('/').next().unwrap_or(""))).collect::<Vec<_>>();

    // A live session: `before`, the page, the file, each with the session's cookie only.
    let mut session = Session::new();
    session.absorb(&[("Set-Cookie".into(), "sid=1; path=/".into())]);
    let (sent, outcome) = grab(&mut session, &site_of("sid=1", false));
    assert!(file(&outcome), "{outcome:?}");
    assert_eq!(paths(&sent), ["Post thanks.php", "Get details.php?id=1&hit=1", "Get get.php?id=1"]);
    assert_eq!(sent.iter().map(cookie).collect::<Vec<_>>(), vec![Some("sid=1".to_string()); 3]);
    assert_eq!(session.header().as_deref(), Some("sid=1"), "the block's cookies are not kept");

    // The session ended: one login, then the block from the start.
    let (sent, outcome) = grab(&mut session, &site_of("sid=2", false));
    assert!(file(&outcome), "{outcome:?}");
    assert_eq!(
        paths(&sent),
        ["Post thanks.php", "Get details.php?id=1&hit=1", "Get login.php?returnto=%2Findex.php", "Post takelogin.php", "Get welcome.php", "Post thanks.php", "Get details.php?id=1&hit=1", "Get get.php?id=1"]
    );
    assert_eq!(cookie(&sent[5]).as_deref(), Some("sid=2"));
    assert_eq!(session.header().as_deref(), Some("sid=2"));

    // Still turned away after the login: the grab fails, one login only.
    let (sent, outcome) = grab(&mut session, &site_of("sid=9", false));
    assert!(matches!(&outcome, Err(SearchError::NoLink(m)) if m.contains("selectors didn't match")), "{outcome:?}");
    assert_eq!(sent.iter().filter(|r| r.url.ends_with("takelogin.php")).count(), 1);

    // A page that shows the session but has no link: no login.
    let mut session = Session::new();
    session.absorb(&[("Set-Cookie".into(), "sid=1; path=/".into())]);
    let (sent, outcome) = grab(&mut session, &site_of("sid=1", true));
    assert!(matches!(&outcome, Err(SearchError::NoLink(m)) if m.contains("selectors didn't match")), "{outcome:?}");
    assert_eq!(paths(&sent), ["Post thanks.php", "Get details.php?id=1&hit=1"]);
}

/// P12 (D-285, `verify/EXPLAINED.toml` `no-login-on-429`): a 429 to a search that went with a
/// session is the site's rate limit: the search fails with it after one request, no login, the
/// session kept. Without a session a 429 still logs in and asks again, as Prowlarr does
/// (`relogin-429`'s add and first search); so do 5xx and 403 with a session.
#[test]
fn a_429_with_a_session_fails_without_logging_in() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrloginpost.yml")).expect("probe definition");
    let def = CompiledDefinition::compile(&text).expect("compiles");
    let site = "http://127.0.0.1:18100/site/loginpost/";
    let mut config = Config::new(&def.definition, site);
    config.set("username", "bob");
    config.set("password", "s3cret");
    let page = b"{\"data\":[]}";
    // The site answers `first` to the search, then a login and the search again.
    let search = |session: &mut Session, first: u16| {
        let mut urls = Vec::new();
        let outcome = run_blocking(def.search(&config, session, &q("x"), clock()), |req| {
            urls.push(req.url.clone());
            match urls.len() {
                1 => answer(first, &[("Retry-After", "60")], b"slow down"),
                2 => answer(302, &[("Location", "welcome.php"), ("Set-Cookie", "sid=new")], b""),
                3 => answer(200, &[], b"<a href=\"logout.php\">Logout</a>"),
                _ => answer(200, &[("Content-Type", "application/json")], page),
            }
        });
        (outcome, urls)
    };

    let mut session = Session::from_cookies(vec![("sid".into(), "old".into())]);
    let (outcome, urls) = search(&mut session, 429);
    assert!(matches!(outcome, Err(SearchError::Status(429))), "{outcome:?}");
    assert_eq!(urls, [format!("{site}api/torrents?q=x")]);
    assert_eq!(session.cookies(), [("sid".to_string(), "old".to_string())]);

    let mut fresh = Session::new();
    let (outcome, urls) = search(&mut fresh, 429);
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(urls.len(), 4, "{urls:?}");
    assert_eq!(urls[1], format!("{site}takelogin.php"));

    for status in [403, 500, 503] {
        let mut session = Session::from_cookies(vec![("sid".into(), "old".into())]);
        let (outcome, urls) = search(&mut session, status);
        assert!(outcome.is_ok(), "{status}: {outcome:?}");
        assert_eq!(urls.len(), 4, "{status}: {urls:?}");
    }
}
