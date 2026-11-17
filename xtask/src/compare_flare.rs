//! `cargo xt compare flare` (PX-b1): what the pinned Prowlarr does with a FlareSolverr proxy. The
//! mock plays FlareSolverr (`dredgr-mock/src/solver.rs`: its public API at 127.0.22.n, working,
//! failing, hanging; one address nothing answers at) and the bot check in front of a site
//! (`clearance` in the site config: every request without the clearance cookie, sent with the
//! solver's user agent, gets the challenge page).
//!
//! Recorded: each solver's add (Prowlarr's test of it) and what it is sent then; per case, on its
//! own site, host and indexer, side by side: the add, searches and grabs, what Prowlarr sends the
//! site and the solver (the command, the URL, `maxTimeout`, cookies, its user agent and cookies
//! on the requests after), what the apps get; which challenge pages make Prowlarr call the solver
//! (status, `Server`, body), a site without challenge, no solver, a solver failing, hanging or
//! down, a challenge it cannot pass, the clearance cookie changed, a Cardigann JSON site, its
//! search sent as a POST, a login site behind the check; last, the indexers' status and health.
//! Written to `verify/golden/<prowlarr>/flare/flare.json`; the rule it shows is replayed by
//! `cargo test -p xtask compare_flare`. Loopback only, inside the rig namespace.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, mock, scrub_key};
use crate::compare_options::item_links;
use crate::compare_sync::set_field;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// The solver's browser's user agent (the mock's default, set explicitly).
pub const SOLVER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

/// The clearance cookie a solved challenge leaves, and the one after the site changed it.
pub const CLEARANCE: &str = "cf_clearance=mock-clearance-1";
pub const CLEARANCE_NEW: &str = "cf_clearance=mock-clearance-2";

/// The solvers: (name and tag, address, the mock's settings for it once every solver is added;
/// Prowlarr adds a solver only when its test passes, `forceSave` or not, so each is first tried
/// as it fails, then added while it works and made to fail).
pub type Solver = (&'static str, &'static str, &'static str);
pub const SOLVERS: &[Solver] = &[
    ("fs", "127.0.22.1", "{}"),
    ("fserr", "127.0.22.2", r#"{"fault":"error"}"#),
    ("fshang", "127.0.22.3", r#"{"fault":"hang"}"#),
    ("fsdown", "127.0.22.4", r#"{"fault":"close"}"#),
];

/// The page Prowlarr has the solver open to test it, served by the mock at that host (it never
/// leaves the rig's namespace), as in `compare proxy`.
pub const PING: (&str, &str, &str) = crate::compare_proxy::PING;

/// The hanging solver's request timeout in Prowlarr (seconds): short, so a hang ends soon.
pub const HANG_TIMEOUT_S: u64 = 5;

/// Cloudflare's interstitial ("Just a moment..."), as the mock's `challenge` fault serves it.
pub const JUST_A_MOMENT: &str = "<!DOCTYPE html><html lang=\"en-US\"><head><title>Just a moment...</title>\
<meta http-equiv=\"refresh\" content=\"390\"></head><body><div class=\"main-wrapper\" role=\"main\">\
<div class=\"main-content\"><noscript><div class=\"h2\"><span id=\"challenge-error-text\">Enable JavaScript and cookies to continue</span></div></noscript>\
</div></div><script>(function(){window._cf_chl_opt={cvId:'3',cZone:'mock.invalid',cType:'managed'};})();</script>\
<script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1\"></script></body></html>";
const ATTENTION: &str = "<!DOCTYPE html><html><head><title>Attention Required! | Cloudflare</title></head><body><div id=\"cf-wrapper\"><h1 data-translate=\"block_headline\">Sorry, you have been blocked</h1></div></body></html>";
const ACCESS_DENIED: &str = "<!DOCTYPE html><html><head><title>Access denied | mock.invalid used Cloudflare to restrict access</title></head><body><span class=\"cf-error-code\">1020</span></body></html>";
const CDN_ONLY: &str = "<!DOCTYPE html><html><head><title>Wait</title></head><body><script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1\"></script></body></html>";
const PLEASE_WAIT: &str = "<!DOCTYPE html><html><head><title>Please Wait... | Cloudflare</title></head><body><div id=\"cf-wrapper\">Please complete the security check</div></body></html>";
const DDOS_GUARD: &str = "<!DOCTYPE html><html><head><title>DDoS-Guard</title></head><body>Checking your browser before accessing mock.invalid</body></html>";

/// The challenge pages: (name, status, headers, body).
pub type Variant = (&'static str, u16, &'static [(&'static str, &'static str)], &'static str);
pub const VARIANTS: &[Variant] = &[
    ("cf403", 403, &[("Server", "cloudflare"), ("cf-mitigated", "challenge")], JUST_A_MOMENT),
    ("cf503", 503, &[("Server", "cloudflare")], JUST_A_MOMENT),
    ("cf429", 429, &[("Server", "cloudflare")], JUST_A_MOMENT),
    ("cf200", 200, &[("Server", "cloudflare")], JUST_A_MOMENT),
    ("plain403", 403, &[], JUST_A_MOMENT),
    ("plain503", 503, &[], JUST_A_MOMENT),
    ("cf403text", 403, &[("Server", "cloudflare")], "Forbidden"),
    ("cf503text", 503, &[("Server", "cloudflare")], "Service unavailable"),
    ("mit403text", 403, &[("cf-mitigated", "challenge")], "Forbidden"),
    ("cfattn", 403, &[("Server", "cloudflare")], ATTENTION),
    ("cfdenied", 403, &[("Server", "cloudflare")], ACCESS_DENIED),
    ("ddos403", 403, &[("Server", "ddos-guard")], DDOS_GUARD),
    ("ddos200", 200, &[("Server", "ddos-guard")], DDOS_GUARD),
    ("cf403case", 403, &[("Server", "Cloudflare")], JUST_A_MOMENT),
    ("cfnginx403", 403, &[("Server", "cloudflare-nginx")], JUST_A_MOMENT),
    ("cf403h1", 403, &[("Server", "cloudflare")], "<!DOCTYPE html><html><head><title>Wait</title></head><body><h1>Just a moment...</h1></body></html>"),
    ("cf403cdn", 403, &[("Server", "cloudflare")], CDN_ONLY),
    ("cf403wait", 403, &[("Server", "cloudflare")], PLEASE_WAIT),
    ("cf503attn", 503, &[("Server", "cloudflare")], ATTENTION),
    ("ddos503", 503, &[("Server", "ddos-guard")], DDOS_GUARD),
    ("ddos403jam", 403, &[("Server", "ddos-guard")], JUST_A_MOMENT),
    ("cf403ddos", 403, &[("Server", "cloudflare")], DDOS_GUARD),
    ("ddos403text", 403, &[("Server", "ddos-guard")], "Forbidden"),
    ("mit403", 403, &[("cf-mitigated", "challenge")], JUST_A_MOMENT),
    ("cf500", 500, &[("Server", "cloudflare")], JUST_A_MOMENT),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Generic Torznab.
    Torznab,
    /// `dredgrbenchjson`, its own copy.
    Json,
    /// `dredgrbenchjson` with its search sent as a POST.
    JsonPost,
    /// `dredgrloginpost`: a form login, then JSON.
    Login,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Search,
    Grab,
    /// The site's clearance cookie changes (the old one gets the challenge).
    Rotate,
}

/// A case: its site (and indexer) name, the last byte of its host 127.0.23.n, its shape, the
/// challenge in front of it (`None`: none), whether it can be passed, the solver tag its indexer
/// holds, and what is done after the add.
pub struct Case {
    pub site: &'static str,
    pub n: u8,
    pub shape: Shape,
    pub challenge: Option<&'static str>,
    pub unsolvable: bool,
    pub tag: Option<&'static str>,
    pub steps: &'static [Step],
}

const fn case(site: &'static str, n: u8, shape: Shape, challenge: Option<&'static str>, tag: Option<&'static str>, steps: &'static [Step]) -> Case {
    Case { site, n, shape, challenge, unsolvable: false, tag, steps }
}

use Step::{Grab, Rotate, Search};

pub fn cases() -> Vec<Case> {
    let mut out = vec![
        case("tsolve", 1, Shape::Torznab, Some("cf403"), Some("fs"), &[Search, Search, Grab, Rotate, Search, Grab]),
        case("tnone", 2, Shape::Torznab, Some("cf403"), None, &[Search, Grab]),
        case("tclean", 3, Shape::Torznab, None, Some("fs"), &[Search, Grab]),
        case("terr", 4, Shape::Torznab, Some("cf403"), Some("fserr"), &[Search]),
        case("thang", 5, Shape::Torznab, Some("cf403"), Some("fshang"), &[Search]),
        case("tdown", 6, Shape::Torznab, Some("cf403"), Some("fsdown"), &[Search]),
        Case { unsolvable: true, ..case("tunsolv", 7, Shape::Torznab, Some("cf403"), Some("fs"), &[Search]) },
        case("cjson", 8, Shape::Json, Some("cf403"), Some("fs"), &[Search, Search, Grab]),
        case("cnone", 9, Shape::Json, Some("cf403"), None, &[Search]),
        case("cpost", 10, Shape::JsonPost, Some("cf403"), Some("fs"), &[Search, Search]),
        case("clogin", 11, Shape::Login, Some("cf403"), Some("fs"), &[Search, Grab]),
    ];
    // Which pages count as a challenge: each but cf403 (tsolve's) on a site of its own.
    for (i, v) in VARIANTS.iter().enumerate().skip(1) {
        let name: &'static str = Box::leak(format!("v-{}", v.0).into_boxed_str());
        out.push(case(name, 19 + i as u8, Shape::Torznab, Some(v.0), Some("fs"), &[Search, Grab]));
    }
    assert!(out.iter().all(|c| c.n < SHARED_N), "a case on the shared host");
    out
}

impl Case {
    pub fn host(&self) -> String {
        format!("127.0.23.{}", self.n)
    }

    fn base(&self) -> String {
        format!("http://{}:{}/", self.host(), rig::MOCK_PORT)
    }

    /// The mock site's name (one path segment, no `-`).
    pub fn mock_site(&self) -> String {
        self.site.replace('-', "")
    }

    /// The definition copy a Cardigann case's indexer uses.
    fn def(&self) -> Option<(String, &'static str)> {
        let from = match self.shape {
            Shape::Torznab => return None,
            Shape::Json | Shape::JsonPost => "dredgrbenchjson",
            Shape::Login => "dredgrloginpost",
        };
        Some((format!("dredgrflare{}", self.mock_site()), from))
    }

    /// The mock site, behind its check with this clearance cookie (`None`: the check lifted).
    fn site_config(&self, clearance: Option<&str>) -> Value {
        let mut site = match self.shape {
            Shape::Torznab => crate::compare_limits::site_config(&self.base(), false),
            Shape::Json | Shape::JsonPost => json!({"kind": "json", "total": 3, "record": true}),
            Shape::Login => {
                let mut s = crate::login::cookie_site(crate::compare_proxy::LOGIN_COOKIE, crate::login::takelogin_ok());
                s["record"] = json!(true);
                s
            }
        };
        site["host"] = json!(self.host());
        if let (Some(name), Some(clearance)) = (self.challenge, clearance) {
            let v = VARIANTS.iter().find(|v| v.0 == name).unwrap_or_else(|| panic!("no challenge {name}"));
            let challenge = json!({"status": v.1, "headers": v.2.iter().map(|(k, val)| json!([k, val])).collect::<Vec<_>>(), "body": v.3});
            site["clearance"] = json!({"cookie": clearance, "user_agent": SOLVER_UA, "challenge": challenge, "unsolvable": self.unsolvable});
        }
        site
    }
}

/// Install a Cardigann case's own copy of its definition, pointing at its site; the POST
/// variant sends its search as a form POST.
fn install_copy(data: &std::path::Path, c: &Case) {
    let Some((name, from)) = c.def() else { return };
    let text = crate::compare::definition_text(from);
    let mut out = String::new();
    let (mut id, mut link, mut post) = (false, false, c.shape != Shape::JsonPost);
    for line in text.lines() {
        if line == format!("id: {from}") {
            out.push_str(&format!("id: {name}\n"));
            id = true;
        } else if line.starts_with("name: ") {
            out.push_str(&format!("name: {name}\n"));
        } else if line.starts_with("  - http://127.0.0.1:") {
            out.push_str(&format!("  - {}\n", c.base()));
            link = true;
        } else {
            out.push_str(line);
            out.push('\n');
            if c.shape == Shape::JsonPost && line == "    - path: api/torrents" {
                out.push_str("      method: post\n");
                post = true;
            }
        }
    }
    assert!(id && link && post, "{from}: no id, link or search path line");
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    std::fs::write(dir.join(format!("{name}.yml")), out).expect("write definition");
}

fn short(s: &str) -> String {
    s.chars().take(600).collect()
}

/// The mock's next sequence numbers: (request log, solver log).
#[derive(Clone, Copy, Debug)]
struct Mark {
    log: u64,
    solver: u64,
}

fn mark() -> Mark {
    let s = mock("GET", "/__mock/stats", None).json();
    Mark { log: s["requests"].as_u64().expect("requests"), solver: s["solver_entries"].as_u64().expect("the mock's solver entries: rebuild it (`cargo build --release -p dredgr-mock`)") }
}

/// A recorded step and the window its traffic is read from once the run is over (`None`: no
/// traffic, or all of the window when `host` is `None`).
struct Pending {
    label: String,
    value: Value,
    window: Option<(Option<String>, Mark, Mark)>,
}

/// The host a solver call's URL names.
fn call_host(e: &Value) -> Option<String> {
    let body: Value = serde_json::from_str(e["body"].as_str()?).ok()?;
    let url = body["url"].as_str()?;
    let rest = url.split_once("://")?.1;
    let authority = rest.split('/').next()?;
    Some(authority.rsplit_once(':').map_or(authority, |(h, _)| h).to_string())
}

fn header(e: &Value, name: &str) -> Value {
    e["headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(name))).map(|kv| kv[1].clone())).unwrap_or(Value::Null)
}

fn site_entry(key: &str, e: &Value) -> Value {
    json!({
        "method": e["method"], "uri": scrub_key(e["uri"].as_str().unwrap_or(""), key), "via": e["via"], "status": e["status"],
        "new_conn": e["conn_req"] == 0, "user_agent": header(e, "user-agent"), "cookie": header(e, "cookie"),
        "headers": e["headers"].as_array().map(|h| h.iter().map(|kv| kv[0].clone()).collect::<Vec<_>>()),
        "body": e["body"],
    })
}

fn solver_entry(key: &str, e: &Value, log: &[Value]) -> Value {
    let request: Value = serde_json::from_str(e["body"].as_str().unwrap_or("")).unwrap_or_else(|_| json!(e["body"]));
    let fetched: Vec<Value> = e["fetched"].as_array().into_iter().flatten().filter_map(|s| log.iter().find(|l| l["seq"] == *s)).map(|l| json!({"method": l["method"], "uri": scrub_key(l["uri"].as_str().unwrap_or(""), key), "status": l["status"], "cookie": header(l, "cookie")})).collect();
    let mut request = request;
    if let Some(u) = request["url"].as_str() {
        request["url"] = json!(scrub_key(u, key));
    }
    json!({
        "solver": e["solver"], "method": e["method"], "uri": e["uri"], "content_type": header(e, "content-type"), "user_agent": header(e, "user-agent"),
        "request": request, "status": e["status"], "outcome": e["outcome"], "fetched": fetched,
    })
}

/// Every step's traffic: its window's site requests (of its host, by Prowlarr or by the solver
/// for it) and solver calls (for its host's URLs); what no step claims is listed last.
fn resolve(key: &str, steps: Vec<Pending>) -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    let calls = mock("GET", "/__mock/solverlog", None).json().as_array().cloned().unwrap_or_default();
    let mut claimed_log = std::collections::HashSet::new();
    let mut claimed_calls = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in steps {
        let mut v = json!({"label": p.label, "answer": p.value});
        if let Some((host, from, to)) = &p.window {
            let host_of = |e: &Value| {
                let h = header(e, "host");
                let h = h.as_str().unwrap_or("");
                h.rsplit_once(':').map_or(h, |(x, _)| x).to_string()
            };
            let site: Vec<&Value> = log
                .iter()
                .filter(|e| e["seq"].as_u64().is_some_and(|s| s >= from.log && s < to.log) && host.as_ref().is_none_or(|h| host_of(e) == *h) && !claimed_log.contains(&e["seq"].as_u64()))
                .collect();
            let solver: Vec<&Value> = calls
                .iter()
                .filter(|e| e["seq"].as_u64().is_some_and(|s| s >= from.solver && s < to.solver) && host.as_ref().is_none_or(|h| call_host(e).as_ref() == Some(h)) && !claimed_calls.contains(&e["seq"].as_u64()))
                .collect();
            claimed_log.extend(site.iter().map(|e| e["seq"].as_u64()));
            claimed_calls.extend(solver.iter().map(|e| e["seq"].as_u64()));
            v["site"] = json!(site.iter().map(|e| site_entry(key, e)).collect::<Vec<_>>());
            v["solver"] = json!(solver.iter().map(|e| solver_entry(key, e, &log)).collect::<Vec<_>>());
        }
        out.push(v);
    }
    let rest_calls: Vec<Value> = calls.iter().filter(|e| !claimed_calls.contains(&e["seq"].as_u64())).map(|e| solver_entry(key, e, &log)).collect();
    out.push(json!({"label": "unclaimed solver calls", "solver": rest_calls}));
    out
}

fn get(key: &str, path: &str) -> crate::http::Reply {
    let sep = if path.contains('?') { '&' } else { '?' };
    crate::http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={key}")), 120).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn add_tag(key: &str, label: &str) -> u64 {
    let r = api(key, "POST", "/api/v1/tag", Some(&json!({"label": label}).to_string()));
    assert_eq!(r.status, 201, "tag {label}: {}", r.body);
    r.json()["id"].as_u64().expect("tag id")
}

/// The indexer resource for a case.
fn indexer_item(ischema: &[Value], c: &Case, tags: &std::collections::BTreeMap<&str, u64>) -> Value {
    let mut item = match c.def() {
        None => crate::compare_newznab::generic_item(ischema, "Torznab", c.site, c.base().trim_end_matches('/'), None, None),
        Some((def, _)) => {
            let mut item = ischema.iter().find(|s| s["definitionName"] == def.as_str()).unwrap_or_else(|| panic!("{def} not in Prowlarr's schema")).clone();
            item["enable"] = json!(true);
            item["appProfileId"] = json!(1);
            item["priority"] = json!(25);
            item["name"] = json!(c.site);
            set_field(&mut item, "baseUrl", json!(c.base()));
            if c.shape == Shape::Login {
                set_field(&mut item, "username", json!("alice"));
                set_field(&mut item, "password", json!("secret"));
            }
            item
        }
    };
    item["tags"] = json!(c.tag.map(|t| vec![tags[t]]).unwrap_or_default());
    item
}

/// A case's add, as a user would (Prowlarr tests the indexer first; `forceSave` where that
/// failed; with the check lifted where even that failed). Adds run one at a time: Prowlarr's
/// test of an indexer being added may share state with another's (one Generic Torznab
/// implementation for all).
fn add_case(key: &str, ischema: &[Value], tags: &std::collections::BTreeMap<&str, u64>, c: &Case) -> (Vec<Pending>, u64) {
    let host = Some(c.host());
    let mut out = Vec::new();
    let item = indexer_item(ischema, c, tags);
    let from = mark();
    let r = api(key, "POST", "/api/v1/indexer", Some(&item.to_string()));
    let mut v = json!({"status": r.status, "body": if r.status == 201 { json!("") } else { json!(short(&r.body)) }});
    let id = if r.status == 201 {
        r.json()["id"].as_u64()
    } else {
        let f = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        v["force_status"] = json!(f.status);
        f.json()["id"].as_u64()
    };
    std::thread::sleep(SETTLE);
    let mut at = mark();
    let id = match id {
        Some(id) => {
            v["id"] = json!(id);
            out.push(Pending { label: format!("{}: add", c.site), value: v, window: Some((host.clone(), from, at)) });
            id
        }
        // Refused even with `forceSave` (a Generic Torznab indexer needs its caps): added with
        // the check lifted, which then comes back.
        None => {
            out.push(Pending { label: format!("{}: add", c.site), value: v, window: Some((host.clone(), from, at)) });
            let from = at;
            assert_eq!(mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(None).to_string())).status, 200);
            let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
            let id = r.json()["id"].as_u64().unwrap_or_else(|| panic!("indexer {} not added without the check: {}", c.site, short(&r.body)));
            assert_eq!(mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(Some(CLEARANCE)).to_string())).status, 200);
            std::thread::sleep(SETTLE);
            at = mark();
            out.push(Pending { label: format!("{}: add without the check", c.site), value: json!({"status": r.status, "id": id}), window: Some((host.clone(), from, at)) });
            id
        }
    };
    (out, id)
}

/// A case's steps after its add (indexer `id`).
fn run_steps(key: &str, c: &Case, id: u64) -> Vec<Pending> {
    let host = Some(c.host());
    let mut out = Vec::new();
    let mut at = mark();
    let mut links: Vec<Option<String>> = Vec::new();
    let mut searches = 0;
    for step in c.steps {
        let from = at;
        let (label, value) = match step {
            Step::Search => {
                searches += 1;
                let r = get(key, &format!("/{id}/api?t=search&q=x"));
                links = item_links(&r.body);
                let mut v = json!({"status": r.status, "items": links.len()});
                if r.status != 200 || links.is_empty() {
                    v["body"] = json!(short(&scrub_key(&r.body, key)));
                    v["retry_after"] = json!(r.header("retry-after"));
                }
                (format!("search {searches}"), v)
            }
            Step::Grab => {
                let Some(Some(link)) = links.first() else {
                    out.push(Pending { label: format!("{}: grab", c.site), value: json!("no release to grab"), window: None });
                    continue;
                };
                let (r, body) = crate::http::request_bytes("GET", link, &[], None, 120).unwrap_or_else(|e| panic!("{link}: {e}"));
                let file = body.first() == Some(&b'd') && body.last() == Some(&b'e');
                let mut v = json!({"status": r.status, "torrent": file && r.status == 200});
                if r.status != 200 {
                    v["body"] = json!(short(&scrub_key(&String::from_utf8_lossy(&body), key)));
                }
                ("grab".to_string(), v)
            }
            Step::Rotate => {
                let r = mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(Some(CLEARANCE_NEW)).to_string()));
                assert_eq!(r.status, 200);
                ("clearance changed".to_string(), json!({"cookie": CLEARANCE_NEW}))
            }
        };
        if *step != Step::Rotate {
            std::thread::sleep(SETTLE);
        }
        at = mark();
        out.push(Pending { label: format!("{}: {label}", c.site), value, window: Some((host.clone(), from, at)) });
    }
    out
}

/// Two indexers bound to the solver on one host, added while the site is open: the check put
/// up, the first searched (the solver called), then the second: whether what the solver gave
/// the first (agent, cookie) serves the second. Alone, after the cases.
fn shared_host(key: &str, ischema: &[Value], tags: &std::collections::BTreeMap<&str, u64>) -> Vec<Pending> {
    let pair = [case("shareA", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[]), case("shareB", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[])];
    let site = pair[0].mock_site();
    let host = Some(pair[0].host());
    assert_eq!(mock("PUT", &format!("/__mock/sites/{site}"), Some(&pair[0].site_config(None).to_string())).status, 200);
    let mut out = Vec::new();
    let mut ids = Vec::new();
    for c in &pair {
        let from = mark();
        let r = api(key, "POST", "/api/v1/indexer", Some(&indexer_item(ischema, c, tags).to_string()));
        assert_eq!(r.status, 201, "adding {}: {}", c.site, short(&r.body));
        ids.push(r.json()["id"].as_u64().expect("id"));
        std::thread::sleep(SETTLE);
        out.push(Pending { label: format!("{}: add, the site open", c.site), value: json!({"status": r.status}), window: Some((host.clone(), from, mark())) });
    }
    assert_eq!(mock("PUT", &format!("/__mock/sites/{site}"), Some(&pair[0].site_config(Some(CLEARANCE)).to_string())).status, 200);
    for (c, id) in [(&pair[0], ids[0]), (&pair[1], ids[1]), (&pair[0], ids[0])] {
        let from = mark();
        let r = get(key, &format!("/{id}/api?t=search&q=x"));
        let mut v = json!({"status": r.status, "items": item_links(&r.body).len()});
        if r.status != 200 {
            v["body"] = json!(short(&scrub_key(&r.body, key)));
        }
        std::thread::sleep(SETTLE);
        out.push(Pending { label: format!("{}: search, the check up", c.site), value: v, window: Some((host.clone(), from, mark())) });
    }
    out
}

/// The shared host's last byte (127.0.23.n).
const SHARED_N: u8 = 60;

/// Prowlarr's view now: the indexers' status and the health checks (run now).
fn status(key: &str, label: &str) -> Pending {
    let from = mark();
    let r = api(key, "POST", "/api/v1/command", Some(r#"{"name":"CheckHealth"}"#));
    assert!(r.status / 100 == 2, "CheckHealth: {} {}", r.status, r.body);
    std::thread::sleep(Duration::from_secs(3));
    let health = api(key, "GET", "/api/v1/health", None).json();
    let statuses = api(key, "GET", "/api/v1/indexerstatus", None).json();
    let statuses: Vec<Value> = statuses.as_array().cloned().unwrap_or_default().iter().map(|s| json!({"indexerId": s["indexerId"], "disabled": s["disabledTill"].is_string(), "mostRecentFailure": s["mostRecentFailure"].is_string()})).collect();
    let health: Vec<Value> = health.as_array().cloned().unwrap_or_default().iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect();
    std::thread::sleep(SETTLE);
    Pending { label: label.into(), value: json!({"health": health, "indexerstatus": statuses}), window: Some((None, from, mark())) }
}

fn solver_item(schema: &[Value], name: &str, url: &str, timeout: Option<u64>, tag: u64) -> Value {
    let mut item = schema.iter().find(|s| s["implementation"] == "FlareSolverr").expect("FlareSolverr in the proxy schema").clone();
    item["name"] = json!(name);
    item["tags"] = json!([tag]);
    let mut host_set = false;
    for f in item["fields"].as_array_mut().expect("fields") {
        match f["name"].as_str().unwrap_or("") {
            "host" => {
                f["value"] = json!(url);
                host_set = true;
            }
            "requestTimeout" => {
                if let Some(t) = timeout {
                    f["value"] = json!(t);
                }
            }
            _ => {}
        }
    }
    assert!(host_set, "no host field in FlareSolverr's schema: {item}");
    item
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/flare"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let cases = cases();
    for c in &cases {
        let r = mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(Some(CLEARANCE)).to_string()));
        assert_eq!(r.status, 200, "mock rejected {}: {}", c.site, r.body);
    }
    let ping = json!({"kind": "json", "host": PING.0, "record": true, "routes": [{"path": PING.1, "content_type": "application/json", "body": PING.2}]});
    assert_eq!(mock("PUT", "/__mock/sites/ping", Some(&ping.to_string())).status, 200);
    let put_solver = |addr: &str, cfg: &str| {
        let mut cfg: Value = serde_json::from_str(cfg).expect("solver config");
        cfg["user_agent"] = json!(SOLVER_UA);
        assert_eq!(mock("PUT", &format!("/__mock/solvers/{addr}"), Some(&cfg.to_string())).status, 200);
    };

    let data = rig::run_dir().join("prowlarr-flare");
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("data dir");
    for c in &cases {
        install_copy(&data, c);
    }
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let started = std::time::Instant::now();
    let key = prowlarr.key.clone();
    let mut steps: Vec<Pending> = Vec::new();
    let pschema = api(&key, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let ischema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let flare = pschema.iter().find(|s| s["implementation"] == "FlareSolverr").cloned().unwrap_or(Value::Null);
    steps.push(Pending { label: "solver schema".into(), value: json!({"fields": flare["fields"].as_array().map(|f| f.iter().map(|f| json!({"name": f["name"], "value": f["value"], "type": f["type"], "unit": f["unit"], "helpText": f["helpText"]})).collect::<Vec<_>>())}), window: None });

    // The solvers, one after another, each with a tag of its name: added as a user would
    // (Prowlarr tests first), with `forceSave` where that failed; then tested.
    let mut tags = std::collections::BTreeMap::new();
    let mut solver_ids = Vec::new();
    let add = |item: &Value, force: bool| api(&key, "POST", if force { "/api/v1/indexerproxy?forceSave=true" } else { "/api/v1/indexerproxy" }, Some(&item.to_string()));
    for &(name, addr, fault) in SOLVERS {
        let tag = add_tag(&key, name);
        tags.insert(name, tag);
        let timeout = (name == "fshang").then_some(HANG_TIMEOUT_S);
        let item = solver_item(&pschema, name, &format!("http://{addr}:{}/", rig::MOCK_PORT), timeout, tag);
        if fault != "{}" {
            put_solver(addr, fault);
            let from = mark();
            let r = add(&item, false);
            let f = add(&item, true);
            assert!(r.status != 201 && f.status != 201, "{name} was added while failing");
            std::thread::sleep(SETTLE);
            let v = json!({"status": r.status, "body": short(&r.body), "force_status": f.status, "force_body": short(&f.body)});
            steps.push(Pending { label: format!("add solver {name}, failing"), value: v, window: Some((None, from, mark())) });
        }
        put_solver(addr, "{}");
        let from = mark();
        let r = add(&item, false);
        assert_eq!(r.status, 201, "adding {name}: {}", r.body);
        let id = r.json()["id"].as_u64().expect("solver id");
        std::thread::sleep(SETTLE);
        steps.push(Pending { label: format!("add solver {name}"), value: json!({"status": r.status}), window: Some((None, from, mark())) });
        solver_ids.push((name, id));
        let from = mark();
        let item = api(&key, "GET", &format!("/api/v1/indexerproxy/{id}"), None).json();
        let r = api(&key, "POST", "/api/v1/indexerproxy/test", Some(&item.to_string()));
        std::thread::sleep(SETTLE);
        steps.push(Pending { label: format!("test solver {name}"), value: json!({"status": r.status, "body": short(&r.body)}), window: Some((None, from, mark())) });
    }
    // The failing solvers made to fail.
    for &(_, addr, fault) in SOLVERS {
        put_solver(addr, fault);
    }
    steps.push(Pending { label: "ids".into(), value: json!({"solvers": solver_ids.iter().map(|(n, id)| json!([n, id])).collect::<Vec<_>>(), "tags": tags}), window: None });

    // The cases' adds one after another; then their steps side by side, each on its own host,
    // one after another within a case.
    let t = std::time::Instant::now();
    let mut ids = Vec::new();
    for c in &cases {
        let (added, id) = add_case(&key, &ischema, &tags, c);
        steps.extend(added);
        ids.push(id);
    }
    eprintln!("adds: {} in {:.0} s", cases.len(), t.elapsed().as_secs_f64());
    let threads = rig::record_threads(cases.len());
    let t = std::time::Instant::now();
    let pairs: Vec<(&Case, u64)> = cases.iter().zip(ids).collect();
    let done = crate::corpus_search::par_map(&pairs, threads, |(c, id)| run_steps(&key, c, *id));
    eprintln!("cases: {} in {:.0} s ({threads} at once)", cases.len(), t.elapsed().as_secs_f64());
    for d in done {
        steps.extend(d);
    }
    steps.extend(shared_host(&key, &ischema, &tags));
    steps.push(status(&key, "status"));

    let doc = json!({
        "prowlarr": version,
        "solver_ua": SOLVER_UA,
        "steps": resolve(&key, steps),
    });
    let path = dir.join("flare.json");
    std::fs::write(&path, serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    eprintln!("recorded in {:.0} s: {}", started.elapsed().as_secs_f64(), path.display());
    for s in doc["steps"].as_array().into_iter().flatten() {
        let solver = s["solver"].as_array().map_or(0, Vec::len);
        let site = s["site"].as_array().map_or(0, Vec::len);
        eprintln!("{:<32} site {site:>2} solver {solver:>2}  {}", s["label"].as_str().unwrap_or(""), short(&s["answer"].to_string()).chars().take(110).collect::<String>());
    }
    true
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    pub(super) fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/flare/flare.json"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare flare`", path.display()))).expect("json")
    }

    pub(super) fn step<'a>(doc: &'a Value, label: &str) -> &'a Value {
        doc["steps"].as_array().expect("steps").iter().find(|s| s["label"] == label).unwrap_or_else(|| panic!("no step {label}"))
    }

    pub(super) fn list(v: &Value) -> &[Value] {
        v.as_array().map_or(&[], Vec::as_slice)
    }

    /// Prowlarr's own requests to the site in a step (not its solver's browser's).
    pub(super) fn own(s: &Value) -> Vec<&Value> {
        list(&s["site"]).iter().filter(|e| e["via"].is_null()).collect()
    }

    /// The steps of the cases (and the shared host), in order.
    fn case_steps(doc: &Value) -> Vec<&Value> {
        let names: Vec<String> = cases().iter().map(|c| format!("{}: ", c.site)).chain(["shareA: ".into(), "shareB: ".into()]).collect();
        list(&doc["steps"]).iter().filter(|s| s["label"].as_str().is_some_and(|l| names.iter().any(|n| l.starts_with(n.as_str())))).collect()
    }

    /// The case a step belongs to.
    fn case_of(s: &Value) -> Option<Case> {
        let label = s["label"].as_str()?;
        cases().into_iter().find(|c| label.starts_with(&format!("{}: ", c.site)))
    }

    /// Which answers Prowlarr takes for a challenge and hands to the solver, and the
    /// alternatives the recording must tell apart from it.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Detect {
        /// Status 403 or 503, `Server` naming Cloudflare or DDoS-Guard, and the page's title
        /// one of their challenge pages'.
        Prowlarr,
        AnyServer,
        AnyStatus,
        CfMitigatedHeader,
        TextAnywhere,
        AnyCloudflarePage,
    }

    const TITLES: &[&str] = &["<title>Just a moment...</title>", "<title>Attention Required! | Cloudflare</title>", "<title>DDoS-Guard</title>"];

    fn detects(rule: Detect, v: &Variant) -> bool {
        let header = |n: &str| v.2.iter().find(|h| h.0.eq_ignore_ascii_case(n)).map(|h| h.1.to_ascii_lowercase());
        let server = header("server").is_some_and(|s| matches!(s.as_str(), "cloudflare" | "cloudflare-nginx" | "ddos-guard"));
        let status = matches!(v.1, 403 | 503);
        let titled = TITLES.iter().any(|t| v.3.contains(t));
        match rule {
            Detect::Prowlarr => status && server && titled,
            Detect::AnyServer => status && titled,
            Detect::AnyStatus => server && titled,
            Detect::CfMitigatedHeader => header("cf-mitigated").as_deref() == Some("challenge") || (status && server && titled),
            Detect::TextAnywhere => status && server && ["Just a moment...", "Attention Required!", "DDoS-Guard"].iter().any(|t| v.3.contains(t)),
            Detect::AnyCloudflarePage => status && server && (titled || v.3.contains("Cloudflare") || v.3.contains("cf-")),
        }
    }

    /// The challenge's first meeting in each case: whether Prowlarr called the solver.
    fn recorded_calls(doc: &Value) -> Vec<(&'static Variant, bool)> {
        let mut out = Vec::new();
        for c in cases().iter().filter(|c| c.tag == Some("fs") && !c.unsolvable && c.shape == Shape::Torznab) {
            let Some(name) = c.challenge else { continue };
            let v = VARIANTS.iter().find(|v| v.0 == name).expect("variant");
            let s = step(doc, &format!("{}: search 1", c.site));
            let challenged = own(s).iter().any(|e| e["status"] == v.1 && e["cookie"].is_null());
            assert!(challenged, "{}: the site's check never answered: {s}", c.site);
            out.push((v, !list(&s["solver"]).is_empty()));
        }
        out
    }

    #[test]
    fn the_solver_is_called_for_challenges_as_recorded() {
        let doc = golden();
        let calls = recorded_calls(&doc);
        assert_eq!(calls.len(), VARIANTS.len());
        for (v, called) in &calls {
            assert_eq!(*called, detects(Detect::Prowlarr, v), "{}: called {called}", v.0);
        }
        for rule in [Detect::AnyServer, Detect::AnyStatus, Detect::CfMitigatedHeader, Detect::TextAnywhere, Detect::AnyCloudflarePage] {
            assert!(calls.iter().any(|(v, called)| *called != detects(rule, v)), "{rule:?} also fits the recording");
        }
    }

    pub(super) fn steps_labelled<'a>(doc: &'a Value, label: &str) -> Vec<&'a Value> {
        list(&doc["steps"]).iter().filter(|s| s["label"] == label).collect()
    }

    /// The cookie a solver's browser last sent the site: what it got past the check with.
    fn solved_cookie(call: &Value) -> Option<&str> {
        list(&call["fetched"]).last()?["cookie"].as_str()
    }

    /// After a solved challenge Prowlarr sends the challenged request again itself (the
    /// solver's page is not used), with the solver's user agent and the cookie it returned.
    #[test]
    fn the_request_is_sent_again_with_what_the_solver_returned() {
        let doc = golden();
        let mut checked = 0;
        for s in case_steps(&doc) {
            let own = own(s);
            for call in list(&s["solver"]).iter().filter(|c| c["outcome"] == "Challenge solved!") {
                let url = call["request"]["url"].as_str().expect("url");
                let cookie = solved_cookie(call).expect("the browser's cookie");
                let at = own.iter().position(|e| url.ends_with(e["uri"].as_str().unwrap_or("\0")) && e["status"] != 200 && e["status"] != 302).unwrap_or_else(|| panic!("{}: no challenged request for {url}", s["label"]));
                let again = own.get(at + 1).unwrap_or_else(|| panic!("{}: not sent again", s["label"]));
                assert_eq!((&again["method"], &again["uri"]), (&own[at]["method"], &own[at]["uri"]), "{}", s["label"]);
                assert_eq!(again["user_agent"].as_str(), Some(SOLVER_UA), "{}", s["label"]);
                let sent = again["cookie"].as_str().unwrap_or("");
                assert!(cookie.split("; ").all(|c| sent.split("; ").any(|x| x == c)), "{}: sent {sent}, the solver's {cookie}", s["label"]);
                checked += 1;
            }
        }
        assert!(checked > 10, "{checked}");
    }

    /// What the solver returned stays with the indexer: its next searches and grabs carry the
    /// agent and cookie and need no solver; when the site changes its cookie, the one request
    /// it challenges calls the solver once and the new cookie serves from then on.
    #[test]
    fn what_the_solver_returned_is_kept() {
        let doc = golden();
        let single = |label: &str, nth: usize, cookie: &str| {
            let s = steps_labelled(&doc, label)[nth];
            let own = own(s);
            assert_eq!(own.len(), 1, "{label}: {s}");
            assert_eq!((own[0]["user_agent"].as_str(), own[0]["cookie"].as_str(), own[0]["status"].as_u64()), (Some(SOLVER_UA), Some(cookie), Some(200)), "{label}");
            assert!(list(&s["solver"]).is_empty(), "{label}: the solver asked again");
        };
        single("tsolve: search 2", 0, CLEARANCE);
        single("tsolve: grab", 0, CLEARANCE);
        single("tsolve: grab", 1, CLEARANCE_NEW);
        single("cjson: search 2", 0, CLEARANCE);
        single("cjson: grab", 0, CLEARANCE);
        single("cpost: search 2", 0, CLEARANCE);
        let rotated = step(&doc, "tsolve: search 3");
        let own = own(rotated);
        assert_eq!(own[0]["cookie"].as_str(), Some(CLEARANCE), "{rotated}");
        assert_eq!(list(&rotated["solver"]).len(), 1, "{rotated}");
        assert_eq!(own.last().expect("sent again")["cookie"].as_str(), Some(CLEARANCE_NEW));
    }

    fn ua(e: &Value) -> &str {
        e["user_agent"].as_str().unwrap_or("")
    }

    /// The solver's agent stays with the host (any indexer bound to a solver sends it there
    /// from then on), its cookie with the indexer: a second indexer on a solved host sends the
    /// agent without the cookie, meets the challenge and calls the solver itself; an indexer
    /// added under a challenge keeps the agent but not the cookie its add's test got. A host
    /// never solved gets Prowlarr's own agent.
    #[test]
    fn the_agent_stays_with_the_host_the_cookie_with_the_indexer() {
        let doc = golden();
        let searches = steps_labelled(&doc, "shareA: search, the check up");
        assert!(ua(own(searches[0])[0]).starts_with("Prowlarr/"), "{}", searches[0]);
        let b = step(&doc, "shareB: search, the check up");
        let first = own(b)[0];
        assert_eq!((ua(first), first["cookie"].as_str(), first["status"].as_u64()), (SOLVER_UA, None, Some(403)), "{b}");
        assert_eq!(list(&b["solver"]).len(), 1, "{b}");
        for case in ["tsolve", "cjson", "clogin"] {
            let s = step(&doc, &format!("{case}: search 1"));
            let first = own(s)[0];
            assert_eq!((ua(first), first["cookie"].as_str()), (SOLVER_UA, None), "{case}: {s}");
            assert!(!list(&s["solver"]).is_empty(), "{case}");
        }
        for label in ["tclean: add", "tclean: search 1", "tclean: grab"] {
            assert!(own(step(&doc, label)).iter().all(|e| ua(e).starts_with("Prowlarr/")), "{label}");
        }
    }

    /// While an indexer is being added (its test before the save) Prowlarr uses the first
    /// solver whatever the indexer's tags; once saved, only a solver sharing a tag: an untagged
    /// indexer's add passes behind the challenge, its first search fails.
    #[test]
    fn an_indexer_being_added_uses_the_first_solver_whatever_its_tags() {
        let doc = golden();
        for case in ["tnone", "cnone"] {
            let add = step(&doc, &format!("{case}: add"));
            assert_eq!(add["answer"]["status"], 201, "{add}");
            assert!(list(&add["solver"]).iter().all(|c| c["solver"] == SOLVERS[0].1 && c["outcome"] == "Challenge solved!"), "{add}");
            assert!(!list(&add["solver"]).is_empty(), "{add}");
            let search = step(&doc, &format!("{case}: search 1"));
            assert!(list(&search["solver"]).is_empty(), "{search}");
            assert_eq!(search["answer"]["status"], 429, "{search}");
            assert!(own(search).iter().all(|e| ua(e).starts_with("Prowlarr/") && e["status"] == 403), "{search}");
        }
    }

    /// A solver is added only when it answers its test: Prowlarr has it open
    /// `https://prowlarr.servarr.com/v1/ping` (`request.get`, as for an indexer) and takes any
    /// answer of `status: ok`; an error, a hang or a closed connection refuses the add,
    /// `forceSave` or not. A failing solver fails the request that met the challenge (one call
    /// per challenged request, the request not sent again): the search answers 429 with
    /// `Retry-After` 60, the indexer backs off, and the health check names the solvers that
    /// fail their periodic test (the ping again).
    #[test]
    fn failing_solvers_fail_the_challenged_request_and_their_adds() {
        let doc = golden();
        let ping = format!("https://{}/{}", PING.0, PING.1);
        for &(name, addr, fault) in SOLVERS {
            let add = step(&doc, &format!("add solver {name}"));
            assert_eq!(add["answer"]["status"], 201, "{add}");
            let mine: Vec<&Value> = list(&add["solver"]).iter().filter(|c| c["solver"] == addr).collect();
            assert_eq!(mine.len(), 1, "{add}");
            assert_eq!((mine[0]["request"]["cmd"].as_str(), mine[0]["request"]["url"].as_str()), (Some("request.get"), Some(ping.as_str())), "{add}");
            if fault == "{}" {
                continue;
            }
            let failing = step(&doc, &format!("add solver {name}, failing"));
            assert_eq!((failing["answer"]["status"].as_u64(), failing["answer"]["force_status"].as_u64()), (Some(400), Some(400)), "{failing}");
            assert!(failing["answer"]["body"].as_str().is_some_and(|b| b.contains("Unable to connect to proxy")), "{failing}");
        }
        for case in ["terr", "thang", "tdown", "tunsolv"] {
            let s = step(&doc, &format!("{case}: search 1"));
            assert_eq!((s["answer"]["status"].as_u64(), s["answer"]["retry_after"].as_str()), (Some(429), Some("60")), "{s}");
            assert!(s["answer"]["body"].as_str().is_some_and(|b| b.contains("Indexer is disabled till")), "{s}");
            let own = own(s);
            assert!(own.iter().all(|e| e["status"] == 403), "{case}: sent again after a failure: {s}");
            assert_eq!(own.len(), list(&s["solver"]).len(), "{case}: one call per challenged request");
        }
        let health = &step(&doc, "status")["answer"]["health"];
        let proxies = list(health).iter().find(|h| h["source"] == "IndexerProxyStatusCheck").expect("the proxies' health check");
        let m = proxies["message"].as_str().expect("message");
        assert!(m.starts_with("Indexer proxies unavailable due to failures: ") && ["fserr", "fshang", "fsdown"].iter().all(|n| m.contains(n)) && !m.contains("fs,") && !m.ends_with(" fs"), "{m}");
    }

    /// Every call Prowlarr makes for an indexer: `POST /v1`, JSON, its own user agent; the
    /// command is the challenged request as it was: `request.get` with its URL, or
    /// `request.post` with its URL, its form body as `postData` and the form's content type;
    /// `maxTimeout` the solver's request timeout in milliseconds; `proxy` empty; never cookies,
    /// a session or anything else. Each follows a request of Prowlarr's to that URL that the site
    /// answered with its challenge.
    #[test]
    fn the_solver_is_asked_for_the_challenged_request() {
        let doc = golden();
        let mut calls = 0;
        for s in case_steps(&doc) {
            let own = own(s);
            for call in list(&s["solver"]) {
                calls += 1;
                assert_eq!((call["method"].as_str(), call["uri"].as_str(), call["content_type"].as_str()), (Some("POST"), Some("/v1"), Some("application/json")), "{}: {call}", s["label"]);
                assert!(call["user_agent"].as_str().is_some_and(|u| u.starts_with("Prowlarr/")), "{call}");
                let r = &call["request"];
                let url = r["url"].as_str().expect("url");
                let path = &url[url.find("://").map(|i| i + 3).and_then(|i| url[i..].find('/').map(|j| i + j)).expect("a path")..];
                let asked = own.iter().find(|e| e["uri"] == path).unwrap_or_else(|| panic!("{}: no request of Prowlarr's to {path}", s["label"]));
                let timeout = if case_of(s).is_some_and(|c| c.tag == Some("fshang")) { HANG_TIMEOUT_S * 1000 } else { 60_000 };
                let mut want = json!({"cmd": "request.get", "maxTimeout": timeout, "proxy": {}, "url": url});
                if asked["method"] == "POST" {
                    want["cmd"] = json!("request.post");
                    want["postData"] = asked["body"].clone();
                    want["headers"] = json!({"contentType": "application/x-www-form-urlencoded"});
                }
                assert_eq!(*r, want, "{}", s["label"]);
            }
        }
        assert!(calls > 10, "only {calls} solver calls recorded");
    }
}

/// PX-b2a (D-221): `flare.json`'s Generic Torznab cases through dredgr's server in process: the
/// recorded site behind its check (the recorded challenge pages, the clearance cookie, the
/// solver's agent) and a solver that hands out what the mock's did (or fails as the case's
/// did), each case's steps as recorded; what dredgr sends the site and the solver held to the
/// rule Prowlarr's record shows. The Cardigann cases (JSON, a POST search, a login) and the adds
/// are replayed through the API in PX-b2b.
#[cfg(test)]
mod replay {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use dredgr_server::api::{Snapshot, State};
    use dredgr_server::config::{IndexerConfig, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use serde_json::{Value, json};

    use super::tests::{golden, list, own, step, steps_labelled};
    use super::{CLEARANCE, CLEARANCE_NEW, Case, HANG_TIMEOUT_S, SHARED_N, SOLVER_UA, SOLVERS, Shape, Step, VARIANTS, cases};
    use crate::compare_options::replay::{ask, limits};
    use crate::compare_options::{CAPS, TORRENT, item_links, site_page};
    use crate::compare_newznab::page;

    /// An answer: status, headers, body.
    type Answer = (u16, Vec<(String, String)>, String);

    /// What a local server answers each request's head and body with.
    type Answering = Arc<dyn Fn(&str, &[u8]) -> Option<Answer> + Send + Sync>;

    /// A request the site got: target, user agent, cookie, the status it answered.
    #[derive(Clone, Debug)]
    struct Hit {
        target: String,
        ua: String,
        cookie: String,
        status: u16,
    }

    /// The case's site: the Torznab answers (caps, the page, the files) behind the check.
    struct Site {
        base: Mutex<String>,
        challenge: Option<&'static super::Variant>,
        /// The check lifted (the shared host's adds).
        open: Mutex<bool>,
        clearance: Mutex<&'static str>,
        unsolvable: bool,
        hits: Mutex<Vec<Hit>>,
    }

    impl Site {
        fn answer(&self, target: &str, ua: &str, cookie: &str) -> Answer {
            let clearance = *self.clearance.lock().unwrap();
            if let Some(v) = self.challenge.filter(|_| !*self.open.lock().unwrap())
                && !(ua == SOLVER_UA && cookie.split("; ").any(|c| c == clearance))
            {
                return (v.1, v.2.iter().map(|(k, val)| (k.to_string(), val.to_string())).collect(), v.3.to_string());
            }
            if target.ends_with("api?t=caps") {
                (200, Vec::new(), page(CAPS))
            } else if target.contains("/dl/") {
                (200, Vec::new(), TORRENT.to_string())
            } else {
                (200, Vec::new(), site_page(&self.base.lock().unwrap()))
            }
        }
    }

    /// The case's solver: the mock's answers (D-220 (2)), or its fault.
    struct Solver {
        fault: &'static str,
        site: Arc<Site>,
        calls: Mutex<Vec<Value>>,
    }

    impl Solver {
        /// The answer, or None: no answer (closed, or hanging when `hang`).
        fn answer(&self, body: &[u8]) -> Option<Answer> {
            let cmd: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            self.calls.lock().unwrap().push(cmd);
            let error = || Some((500, Vec::new(), json!({"status": "error", "message": "Error: Error solving the challenge. Timeout after 60.0 seconds."}).to_string()));
            if self.fault.contains("error") || self.site.unsolvable {
                return error();
            }
            if self.fault.contains("hang") || self.fault.contains("close") {
                return None;
            }
            let (name, value) = self.site.clearance.lock().unwrap().split_once('=').expect("a cookie");
            let solution = json!({"url": "", "status": 200, "headers": {}, "response": "", "cookies": [{"name": name, "value": value}], "userAgent": SOLVER_UA});
            Some((200, Vec::new(), json!({"status": "ok", "message": "Challenge solved!", "solution": solution}).to_string()))
        }
    }

    fn header(head: &str, name: &str) -> String {
        head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())).unwrap_or_default()
    }

    /// Serve `answer` (head, body) on a port of its own; None closes the connection, or keeps
    /// it silent when `hang`.
    async fn serve(answer: Answering, hang: bool) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let answer = Arc::clone(&answer);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let end = loop {
                            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break i + 4;
                            }
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let len: usize = header(&head, "content-length").parse().unwrap_or(0);
                        while buf.len() < end + len {
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let body: Vec<u8> = buf.drain(..end + len).skip(end).collect();
                        let Some((status, headers, text)) = answer(&head, &body) else {
                            if hang {
                                std::future::pending::<()>().await;
                            }
                            return;
                        };
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", text.len());
                        for (k, v) in headers {
                            out.push_str(&format!("{k}: {v}\r\n"));
                        }
                        out.push_str("\r\n");
                        out.push_str(&text);
                        if s.write_all(out.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        addr
    }

    async fn start_site(c: &Case) -> (Arc<Site>, String) {
        let site = Arc::new(Site {
            base: Mutex::default(),
            challenge: c.challenge.map(|n| VARIANTS.iter().find(|v| v.0 == n).expect("variant")),
            open: Mutex::new(false),
            clearance: Mutex::new(CLEARANCE),
            unsolvable: c.unsolvable,
            hits: Mutex::default(),
        });
        let s = Arc::clone(&site);
        let addr = serve(
            Arc::new(move |head, _| {
                let target = head.split(' ').nth(1).unwrap_or("").to_string();
                let (ua, cookie) = (header(head, "user-agent"), header(head, "cookie"));
                let (status, headers, body) = s.answer(&target, &ua, &cookie);
                s.hits.lock().unwrap().push(Hit { target, ua, cookie, status });
                Some((status, headers, body))
            }),
            false,
        )
        .await;
        let base = format!("http://{addr}/");
        *site.base.lock().unwrap() = base.clone();
        (site, base)
    }

    /// The case's solver (none for a case without one) and its address.
    async fn start_solver(c: &Case, site: &Arc<Site>) -> Option<(Arc<Solver>, dredgr_server::solver::Solver)> {
        let tag = c.tag?;
        let fault = SOLVERS.iter().find(|s| s.0 == tag).expect("solver").2;
        let solver = Arc::new(Solver { fault, site: Arc::clone(site), calls: Mutex::default() });
        let s = Arc::clone(&solver);
        let addr = serve(Arc::new(move |_, body| s.answer(body)), fault.contains("hang")).await;
        let timeout = Duration::from_secs(if tag == "fshang" { HANG_TIMEOUT_S } else { 60 });
        Some((solver, dredgr_server::solver::Solver { url: format!("http://{addr}/"), timeout }))
    }

    fn indexer(id: u32, name: &str, base: &str, solver: Option<dredgr_server::solver::Solver>, shared: &dredgr_server::proxy::Shared) -> Arc<Indexer> {
        let generic = TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        let cfg = IndexerConfig { id, name: name.into(), definition: None, torznab: Some(generic), newznab: None, base_url: base.trim_end_matches('/').to_string(), settings: Vec::new(), request_timeout_s: None, tags: Vec::new(), sync_profile: 1, options: Default::default(), source: Default::default() };
        Arc::new(Indexer::with_limits(cfg, limits()).globally(shared.clone()).solving(solver))
    }

    fn state(indexers: Vec<Arc<Indexer>>) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(30).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: indexers.into_iter().map(|ix| (ix.id, ix)).collect() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    /// The path and query of a URL.
    fn path(url: &str) -> &str {
        let rest = url.split_once("://").map_or(url, |(_, r)| r);
        rest.find('/').map_or("/", |i| &rest[i..])
    }

    /// One step of dredgr's against Prowlarr's recorded `theirs`: what the solver was asked
    /// and what the site was sent; the differences.
    fn compare(label: &str, theirs: &Value, hits: &[Hit], calls: &[Value], timeout_ms: u64, first_agent: bool) -> Vec<String> {
        let mut out = Vec::new();
        let their_calls = list(&theirs["solver"]);
        let their_paths: Vec<&str> = their_calls.iter().filter_map(|c| c["request"]["url"].as_str()).map(path).collect();
        // Called where Prowlarr called, as often or less (its cookies kept, D-221), never more.
        if their_calls.is_empty() != calls.is_empty() || calls.len() > their_calls.len() {
            out.push(format!("{label}: solver calls: prowlarr {their_paths:?} | dredgr {:?}", calls.iter().map(|c| c["url"].as_str().map(path)).collect::<Vec<_>>()));
        }
        for c in calls {
            let url = c["url"].as_str().unwrap_or("");
            let want = json!({"cmd": "request.get", "url": url, "maxTimeout": timeout_ms, "proxy": {}});
            if *c != want || !their_paths.contains(&path(url)) {
                out.push(format!("{label}: the call {c}, Prowlarr's for {their_paths:?}"));
            }
        }
        let theirs_own = own(theirs);
        let solved = their_calls.iter().any(|c| c["outcome"] == "Challenge solved!");
        // After a call that solved, the challenged request again with the agent and cookie; a
        // failed call ends the request (every request the site answered with its check).
        for (i, h) in hits.iter().enumerate() {
            let challenged = h.status != 200 && h.status != 302;
            if challenged && !calls.is_empty() {
                match hits.get(i + 1) {
                    Some(next) if solved && next.target == h.target && (next.ua != SOLVER_UA || !next.cookie.contains("cf_clearance=")) => out.push(format!("{label}: sent again without the solver's agent and cookie: {next:?}")),
                    Some(next) if !solved && next.target == h.target => out.push(format!("{label}: sent again after a failed call: {next:?}")),
                    _ => {}
                }
            }
        }
        if !solved && !their_calls.is_empty() && hits.iter().any(|h| h.status == 200) {
            out.push(format!("{label}: a failing solver, yet the site answered: {hits:?}"));
        }
        // Where Prowlarr's last request carried a cookie, dredgr's did, the same.
        let their_last = theirs_own.last().and_then(|e| e["cookie"].as_str());
        let ours_last = hits.last().map(|h| h.cookie.as_str()).filter(|c| !c.is_empty());
        if their_last != ours_last && theirs_own.last().is_some_and(|e| e["status"] == 200) {
            out.push(format!("{label}: the last request's cookie: prowlarr {their_last:?} | dredgr {ours_last:?}"));
        }
        // The agent of the first request: the solver's where Prowlarr sent it (the host solved
        // before for an indexer bound to a solver), else dredgr's own.
        if first_agent {
            let theirs_solver = theirs_own.first().is_some_and(|e| e["user_agent"] == SOLVER_UA);
            let ours_solver = hits.first().is_some_and(|h| h.ua == SOLVER_UA);
            if theirs_solver != ours_solver {
                out.push(format!("{label}: the first request's agent: prowlarr solver's {theirs_solver} | dredgr solver's {ours_solver}"));
            }
        }
        if !calls.is_empty() || !their_calls.is_empty() {
            // Not an agent of the solver's before it was ever asked for this host.
        } else if hits.iter().any(|h| h.ua == SOLVER_UA) && theirs_own.iter().all(|e| e["user_agent"] != SOLVER_UA) {
            out.push(format!("{label}: the solver's agent sent where Prowlarr sent its own: {hits:?}"));
        }
        out
    }

    /// One case's steps through the server; its differences.
    async fn case(doc: Arc<Value>, c: Case) -> Vec<String> {
        let (site, base) = start_site(&c).await;
        let solver = start_solver(&c, &site).await;
        let shared = dredgr_server::proxy::Shared::default();
        let timeout_ms = solver.as_ref().map_or(0, |s| u64::try_from(s.1.timeout.as_millis()).expect("ms"));
        let s = state(vec![indexer(1, c.site, &base, solver.as_ref().map(|s| s.1.clone()), &shared)]);
        let mut out = Vec::new();
        let (mut searches, mut grabs) = (0, 0);
        let mut links: Vec<Option<String>> = Vec::new();
        for st in c.steps {
            let (label, answer) = match st {
                Step::Rotate => {
                    *site.clearance.lock().unwrap() = CLEARANCE_NEW;
                    continue;
                }
                Step::Search => {
                    searches += 1;
                    let got = ask(&s, "/1/api?t=search&q=x&apikey=k").await;
                    links = item_links(&got.body);
                    (format!("{}: search {searches}", c.site), (got.status, links.len()))
                }
                Step::Grab => {
                    grabs += 1;
                    let Some(Some(link)) = links.first() else {
                        let theirs = steps_labelled(&doc, &format!("{}: grab", c.site))[grabs - 1];
                        if theirs["answer"] != "no release to grab" {
                            out.push(format!("{}: no release to grab, Prowlarr's {}", c.site, theirs["answer"]));
                        }
                        continue;
                    };
                    let got = ask(&s, link.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                    (format!("{}: grab", c.site), (got.status, usize::from(got.body == TORRENT)))
                }
            };
            // As Prowlarr's run: the next step after the host's spacing, past the search's
            // sharing of a finished run (2 s).
            tokio::time::sleep(super::SETTLE).await;
            let theirs = if *st == Step::Grab { steps_labelled(&doc, &label)[grabs - 1] } else { step(&doc, &label) };
            let hits = std::mem::take(&mut *site.hits.lock().unwrap());
            let calls = solver.as_ref().map(|s| std::mem::take(&mut *s.0.calls.lock().unwrap())).unwrap_or_default();
            out.extend(compare(&label, theirs, &hits, &calls, timeout_ms, false));
            // Where Prowlarr's answer was the site's, dredgr's is the same: searches with as
            // many releases, grabs with the file. Failures: PX-b3.
            let (status, n) = (theirs["answer"]["status"].as_u64(), theirs["answer"]["items"].as_u64().or_else(|| theirs["answer"]["torrent"].as_bool().map(u64::from)));
            if status == Some(200) && (u64::from(answer.0), u64::try_from(answer.1).ok()) != (200, n) {
                out.push(format!("{label}: prowlarr 200 with {n:?} | dredgr {answer:?}"));
            }
        }
        out
    }

    /// The shared host: two indexers bound to the solver on one site, searched A, B, A.
    async fn shared_host(doc: Arc<Value>) -> Vec<String> {
        let c = super::case("shareA", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[]);
        let (site, base) = start_site(&c).await;
        let (solver, config) = start_solver(&c, &site).await.expect("a solver");
        let shared = dredgr_server::proxy::Shared::default();
        let s = state(vec![indexer(1, "shareA", &base, Some(config.clone()), &shared), indexer(2, "shareB", &base, Some(config), &shared)]);
        // Added while the site is open, as recorded: their caps fetched then.
        *site.open.lock().unwrap() = true;
        for id in [1, 2] {
            let got = ask(&s, &format!("/{id}/api?t=search&q=open&apikey=k")).await;
            assert_eq!(got.status, 200, "{}", got.body);
        }
        *site.open.lock().unwrap() = false;
        site.hits.lock().unwrap().clear();
        let mut out = Vec::new();
        let theirs_a = steps_labelled(&doc, "shareA: search, the check up");
        let theirs = [theirs_a[0], step(&doc, "shareB: search, the check up"), theirs_a[1]];
        for (i, (id, name)) in [(1, "shareA"), (2, "shareB"), (1, "shareA")].into_iter().enumerate() {
            let got = ask(&s, &format!("/{id}/api?t=search&q=x&apikey=k")).await;
            tokio::time::sleep(super::SETTLE).await;
            let label = format!("{name}: search {}", i + 1);
            if got.status != 200 || item_links(&got.body).is_empty() {
                out.push(format!("{label}: {} {:.200}", got.status, got.body));
            }
            let hits = std::mem::take(&mut *site.hits.lock().unwrap());
            let calls = std::mem::take(&mut *solver.calls.lock().unwrap());
            out.extend(compare(&label, theirs[i], &hits, &calls, 60_000, true));
        }
        out
    }

    /// The Generic Torznab cases and the shared host, all at once.
    #[tokio::test]
    async fn the_generic_cases_through_the_server_by_the_rule() {
        let doc = Arc::new(golden());
        let mut runs = Vec::new();
        for c in cases().into_iter().filter(|c| c.shape == Shape::Torznab) {
            runs.push(tokio::spawn(case(Arc::clone(&doc), c)));
        }
        runs.push(tokio::spawn(shared_host(Arc::clone(&doc))));
        let n = runs.len();
        let mut all = Vec::new();
        for r in runs {
            all.extend(r.await.expect("case"));
        }
        assert!(n >= 30, "{n} cases");
        assert!(all.is_empty(), "{} differences:\n{}", all.len(), all.join("\n"));
    }
}
