//! `cargo xt compare flare`: what the pinned Prowlarr does with a FlareSolverr proxy. The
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
//! search sent as a POST, a login site behind the check; an HTTP proxy and solvers sharing an
//! indexer's tags (which carries it); last, the indexers' status and health.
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
pub const SOLVER_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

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
    (
        "cf403h1",
        403,
        &[("Server", "cloudflare")],
        "<!DOCTYPE html><html><head><title>Wait</title></head><body><h1>Just a moment...</h1></body></html>",
    ),
    ("cf403cdn", 403, &[("Server", "cloudflare")], CDN_ONLY),
    ("cf403wait", 403, &[("Server", "cloudflare")], PLEASE_WAIT),
    ("cf503attn", 503, &[("Server", "cloudflare")], ATTENTION),
    ("ddos503", 503, &[("Server", "ddos-guard")], DDOS_GUARD),
    ("ddos403jam", 403, &[("Server", "ddos-guard")], JUST_A_MOMENT),
    ("cf403ddos", 403, &[("Server", "cloudflare")], DDOS_GUARD),
    ("ddos403text", 403, &[("Server", "ddos-guard")], "Forbidden"),
    ("mit403", 403, &[("cf-mitigated", "challenge")], JUST_A_MOMENT),
    ("cf500", 500, &[("Server", "cloudflare")], JUST_A_MOMENT),
    ("plain429", 429, &[], "slow down"),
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

const fn case(
    site: &'static str,
    n: u8,
    shape: Shape,
    challenge: Option<&'static str>,
    tag: Option<&'static str>,
    steps: &'static [Step],
) -> Case {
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
        case("t429cf", 12, Shape::Torznab, Some("cf429"), None, &[Search]),
    ];
    for (i, v) in VARIANTS.iter().enumerate().filter(|(_, v)| v.0 != "cf403") {
        let name: &'static str = Box::leak(format!("v-{}", v.0).into_boxed_str());
        out.push(case(name, 19 + i as u8, Shape::Torznab, Some(v.0), Some("fs"), &[Search, Grab]));
    }
    assert!(out.iter().all(|c| c.n < SHARED_N), "a case on the shared host");
    out
}

impl Case {
    pub fn host(&self) -> String {
        rig::Range::Flare.host(self.n as usize)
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

/// A Cardigann case's own copy of its definition, pointing at `base`: (its id, its text). The
/// POST variant sends its search as a form POST.
pub fn definition_copy(c: &Case, base: &str) -> Option<(String, String)> {
    let (name, from) = c.def()?;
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
            out.push_str(&format!("  - {base}\n"));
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
    Some((name, out))
}

fn install_copy(data: &std::path::Path, c: &Case) {
    let Some((name, text)) = definition_copy(c, &c.base()) else { return };
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    std::fs::write(dir.join(format!("{name}.yml")), text).expect("write definition");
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
    Mark {
        log: s["requests"].as_u64().expect("requests"),
        solver: s["solver_entries"]
            .as_u64()
            .expect("the mock's solver entries: rebuild it (`cargo build --release -p dredgr-mock`)"),
    }
}

/// A recorded step and the window its traffic is read from once the run is over (`None`: no
/// traffic, or all of the window when `host` is `None`).
struct Pending {
    label: String,
    value: Value,
    window: Option<(Option<String>, Mark, Mark)>,
}

fn call_host(e: &Value) -> Option<String> {
    let body: Value = serde_json::from_str(e["body"].as_str()?).ok()?;
    let url = body["url"].as_str()?;
    let rest = url.split_once("://")?.1;
    let authority = rest.split('/').next()?;
    Some(authority.rsplit_once(':').map_or(authority, |(h, _)| h).to_string())
}

fn header(e: &Value, name: &str) -> Value {
    e["headers"]
        .as_array()
        .and_then(|h| {
            h.iter().find(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(name))).map(|kv| kv[1].clone())
        })
        .unwrap_or(Value::Null)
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
                .filter(|e| {
                    e["seq"].as_u64().is_some_and(|s| s >= from.log && s < to.log)
                        && host.as_ref().is_none_or(|h| host_of(e) == *h)
                        && !claimed_log.contains(&e["seq"].as_u64())
                })
                .collect();
            let solver: Vec<&Value> = calls
                .iter()
                .filter(|e| {
                    e["seq"].as_u64().is_some_and(|s| s >= from.solver && s < to.solver)
                        && host.as_ref().is_none_or(|h| call_host(e).as_ref() == Some(h))
                        && !claimed_calls.contains(&e["seq"].as_u64())
                })
                .collect();
            claimed_log.extend(site.iter().map(|e| e["seq"].as_u64()));
            claimed_calls.extend(solver.iter().map(|e| e["seq"].as_u64()));
            v["site"] = json!(site.iter().map(|e| site_entry(key, e)).collect::<Vec<_>>());
            v["solver"] = json!(solver.iter().map(|e| solver_entry(key, e, &log)).collect::<Vec<_>>());
        }
        out.push(v);
    }
    let rest_calls: Vec<Value> = calls
        .iter()
        .filter(|e| !claimed_calls.contains(&e["seq"].as_u64()))
        .map(|e| solver_entry(key, e, &log))
        .collect();
    out.push(json!({"label": "unclaimed solver calls", "solver": rest_calls}));
    out
}

fn get(key: &str, path: &str) -> crate::http::Reply {
    let sep = if path.contains('?') { '&' } else { '?' };
    crate::http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={key}")), 120)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn add_tag(key: &str, label: &str) -> u64 {
    let r = api(key, "POST", "/api/v1/tag", Some(&json!({"label": label}).to_string()));
    assert_eq!(r.status, 201, "tag {label}: {}", r.body);
    r.json()["id"].as_u64().expect("tag id")
}

fn indexer_item(ischema: &[Value], c: &Case, tags: &std::collections::BTreeMap<&str, u64>) -> Value {
    let mut item = match c.def() {
        None => {
            crate::compare_newznab::generic_item(ischema, "Torznab", c.site, c.base().trim_end_matches('/'), None, None)
        }
        Some((def, _)) => {
            let mut item = ischema
                .iter()
                .find(|s| s["definitionName"] == def.as_str())
                .unwrap_or_else(|| panic!("{def} not in Prowlarr's schema"))
                .clone();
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
fn add_case(
    key: &str,
    ischema: &[Value],
    tags: &std::collections::BTreeMap<&str, u64>,
    c: &Case,
) -> (Vec<Pending>, u64) {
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
            assert_eq!(
                mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(None).to_string())).status,
                200
            );
            let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
            let id = r.json()["id"]
                .as_u64()
                .unwrap_or_else(|| panic!("indexer {} not added without the check: {}", c.site, short(&r.body)));
            assert_eq!(
                mock(
                    "PUT",
                    &format!("/__mock/sites/{}", c.mock_site()),
                    Some(&c.site_config(Some(CLEARANCE)).to_string())
                )
                .status,
                200
            );
            std::thread::sleep(SETTLE);
            at = mark();
            out.push(Pending {
                label: format!("{}: add without the check", c.site),
                value: json!({"status": r.status, "id": id}),
                window: Some((host.clone(), from, at)),
            });
            id
        }
    };
    (out, id)
}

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
                    out.push(Pending {
                        label: format!("{}: grab", c.site),
                        value: json!("no release to grab"),
                        window: None,
                    });
                    continue;
                };
                let (r, body) =
                    crate::http::request_bytes("GET", link, &[], None, 120).unwrap_or_else(|e| panic!("{link}: {e}"));
                let file = body.first() == Some(&b'd') && body.last() == Some(&b'e');
                let mut v = json!({"status": r.status, "torrent": file && r.status == 200});
                if r.status != 200 {
                    v["body"] = json!(short(&scrub_key(&String::from_utf8_lossy(&body), key)));
                }
                ("grab".to_string(), v)
            }
            Step::Rotate => {
                let r = mock(
                    "PUT",
                    &format!("/__mock/sites/{}", c.mock_site()),
                    Some(&c.site_config(Some(CLEARANCE_NEW)).to_string()),
                );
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
    let pair = [
        case("shareA", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[]),
        case("shareB", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[]),
    ];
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
        out.push(Pending {
            label: format!("{}: add, the site open", c.site),
            value: json!({"status": r.status}),
            window: Some((host.clone(), from, mark())),
        });
    }
    assert_eq!(
        mock("PUT", &format!("/__mock/sites/{site}"), Some(&pair[0].site_config(Some(CLEARANCE)).to_string())).status,
        200
    );
    for (c, id) in [(&pair[0], ids[0]), (&pair[1], ids[1]), (&pair[0], ids[0])] {
        let from = mark();
        let r = get(key, &format!("/{id}/api?t=search&q=x"));
        let mut v = json!({"status": r.status, "items": item_links(&r.body).len()});
        if r.status != 200 {
            v["body"] = json!(short(&scrub_key(&r.body, key)));
        }
        std::thread::sleep(SETTLE);
        out.push(Pending {
            label: format!("{}: search, the check up", c.site),
            value: v,
            window: Some((host.clone(), from, mark())),
        });
    }
    out
}

/// The shared host's last byte (127.0.23.n).
const SHARED_N: u8 = 60;

/// The mixed binding: an HTTP proxy and two solvers, each (name, address),
/// added in this order so their ids rise: `fsmixb` (tags mixB, mixC), then `pmix` (mixA, mixB),
/// then `fsmixa` (mixA, mixC). Indexer `mixA` shares tags with `pmix` and the higher `fsmixa`,
/// `mixB` with the lower `fsmixb` and `pmix`, `mixC` with both solvers: which of them carries
/// each (one, or a proxy and a solver together; which solver of two).
pub const MIX_SOLVER_B: (&str, &str) = ("fsmixb", "127.0.22.5");
pub const MIX_PROXY: (&str, &str) = ("pmix", "127.0.21.1");
pub const MIX_SOLVER_A: (&str, &str) = ("fsmixa", "127.0.22.6");

pub fn mixed_cases() -> [Case; 3] {
    [
        case("mixA", SHARED_N + 1, Shape::Torznab, Some("cf403"), Some("mixA"), &[Search, Grab]),
        case("mixB", SHARED_N + 2, Shape::Torznab, Some("cf403"), Some("mixB"), &[Search, Grab]),
        case("mixC", SHARED_N + 3, Shape::Torznab, Some("cf403"), Some("mixC"), &[Search, Grab]),
    ]
}

/// The mixed binding: the proxy and solvers added (tested by Prowlarr, as a user would), the
/// indexers added and searched; whose address the site's requests come `via` and which solver
/// is called show who carries each indexer. After the cases and the shared host, alone.
fn mixed(
    key: &str,
    pschema: &[Value],
    ischema: &[Value],
    tags: &mut std::collections::BTreeMap<&str, u64>,
) -> Vec<Pending> {
    let mut out = Vec::new();
    let (ta, tb, tc) = (add_tag(key, "mixA"), add_tag(key, "mixB"), add_tag(key, "mixC"));
    tags.insert("mixA", ta);
    tags.insert("mixB", tb);
    tags.insert("mixC", tc);
    assert_eq!(mock("PUT", &format!("/__mock/proxies/{}", MIX_PROXY.1), Some("{}")).status, 200);
    let mut ids = Vec::new();
    for (name, addr, item) in [
        (
            MIX_SOLVER_B.0,
            MIX_SOLVER_B.1,
            solver_item(
                pschema,
                MIX_SOLVER_B.0,
                &format!("http://{}:{}/", MIX_SOLVER_B.1, rig::MOCK_PORT),
                None,
                &[tb, tc],
            ),
        ),
        (
            MIX_PROXY.0,
            MIX_PROXY.1,
            crate::compare_proxy::proxy_item(
                pschema,
                MIX_PROXY.0,
                "Http",
                MIX_PROXY.1,
                rig::MOCK_PROXY_PORT,
                ("", ""),
                &[ta, tb],
            ),
        ),
        (
            MIX_SOLVER_A.0,
            MIX_SOLVER_A.1,
            solver_item(
                pschema,
                MIX_SOLVER_A.0,
                &format!("http://{}:{}/", MIX_SOLVER_A.1, rig::MOCK_PORT),
                None,
                &[ta, tc],
            ),
        ),
    ] {
        if name != MIX_PROXY.0 {
            let cfg = json!({"user_agent": SOLVER_UA});
            assert_eq!(mock("PUT", &format!("/__mock/solvers/{addr}"), Some(&cfg.to_string())).status, 200);
        }
        let from = mark();
        let r = api(key, "POST", "/api/v1/indexerproxy", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {name}: {}", r.body);
        let id = r.json()["id"].as_u64().expect("id");
        std::thread::sleep(SETTLE);
        out.push(Pending {
            label: format!("add {name}"),
            value: json!({"status": r.status, "id": id, "tags": item["tags"]}),
            window: Some((None, from, mark())),
        });
        ids.push(json!([name, id]));
    }
    out.push(Pending {
        label: "mixed ids".into(),
        value: json!({"proxies": ids, "tags": {"mixA": ta, "mixB": tb, "mixC": tc}}),
        window: None,
    });
    let cases = mixed_cases();
    for c in &cases {
        assert_eq!(
            mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(Some(CLEARANCE)).to_string()))
                .status,
            200
        );
    }
    for c in &cases {
        let (added, id) = add_case(key, ischema, tags, c);
        out.extend(added);
        out.extend(run_steps(key, c, id));
    }
    out
}

/// Prowlarr's view now: the indexers' status and the health checks (run now).
fn status(key: &str, label: &str) -> Pending {
    let from = mark();
    let r = api(key, "POST", "/api/v1/command", Some(r#"{"name":"CheckHealth"}"#));
    assert!(r.status / 100 == 2, "CheckHealth: {} {}", r.status, r.body);
    std::thread::sleep(Duration::from_secs(3));
    let health = api(key, "GET", "/api/v1/health", None).json();
    let statuses = api(key, "GET", "/api/v1/indexerstatus", None).json();
    let statuses: Vec<Value> = statuses.as_array().cloned().unwrap_or_default().iter().map(|s| json!({"indexerId": s["indexerId"], "disabled": s["disabledTill"].is_string(), "mostRecentFailure": s["mostRecentFailure"].is_string()})).collect();
    let health: Vec<Value> = health
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]}))
        .collect();
    std::thread::sleep(SETTLE);
    Pending {
        label: label.into(),
        value: json!({"health": health, "indexerstatus": statuses}),
        window: Some((None, from, mark())),
    }
}

pub(crate) fn solver_item(schema: &[Value], name: &str, url: &str, timeout: Option<u64>, tags: &[u64]) -> Value {
    let mut item = schema
        .iter()
        .find(|s| s["implementation"] == "FlareSolverr")
        .expect("FlareSolverr in the proxy schema")
        .clone();
    item["name"] = json!(name);
    item["tags"] = json!(tags);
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
    assert!(
        SOLVERS.iter().map(|s| s.1).chain([MIX_SOLVER_A.1, MIX_SOLVER_B.1]).all(|h| rig::Range::Solvers.contains(h)),
        "a solver outside the solvers' range"
    );
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/flare"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let cases = cases();
    for c in &cases {
        let r =
            mock("PUT", &format!("/__mock/sites/{}", c.mock_site()), Some(&c.site_config(Some(CLEARANCE)).to_string()));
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
    let pschema =
        api(&key, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let ischema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let flare = pschema.iter().find(|s| s["implementation"] == "FlareSolverr").cloned().unwrap_or(Value::Null);
    steps.push(Pending { label: "solver schema".into(), value: json!({"fields": flare["fields"].as_array().map(|f| f.iter().map(|f| json!({"name": f["name"], "value": f["value"], "type": f["type"], "unit": f["unit"], "helpText": f["helpText"]})).collect::<Vec<_>>())}), window: None });

    let mut tags = std::collections::BTreeMap::new();
    let mut solver_ids = Vec::new();
    let add = |item: &Value, force: bool| {
        api(
            &key,
            "POST",
            if force { "/api/v1/indexerproxy?forceSave=true" } else { "/api/v1/indexerproxy" },
            Some(&item.to_string()),
        )
    };
    for &(name, addr, fault) in SOLVERS {
        let tag = add_tag(&key, name);
        tags.insert(name, tag);
        let timeout = (name == "fshang").then_some(HANG_TIMEOUT_S);
        let item = solver_item(&pschema, name, &format!("http://{addr}:{}/", rig::MOCK_PORT), timeout, &[tag]);
        if fault != "{}" {
            put_solver(addr, fault);
            let from = mark();
            let r = add(&item, false);
            let f = add(&item, true);
            assert!(r.status != 201 && f.status != 201, "{name} was added while failing");
            std::thread::sleep(SETTLE);
            let v = json!({"status": r.status, "body": short(&r.body), "force_status": f.status, "force_body": short(&f.body)});
            steps.push(Pending {
                label: format!("add solver {name}, failing"),
                value: v,
                window: Some((None, from, mark())),
            });
        }
        put_solver(addr, "{}");
        let from = mark();
        let r = add(&item, false);
        assert_eq!(r.status, 201, "adding {name}: {}", r.body);
        let id = r.json()["id"].as_u64().expect("solver id");
        std::thread::sleep(SETTLE);
        steps.push(Pending {
            label: format!("add solver {name}"),
            value: json!({"status": r.status}),
            window: Some((None, from, mark())),
        });
        solver_ids.push((name, id));
        let from = mark();
        let item = api(&key, "GET", &format!("/api/v1/indexerproxy/{id}"), None).json();
        let r = api(&key, "POST", "/api/v1/indexerproxy/test", Some(&item.to_string()));
        std::thread::sleep(SETTLE);
        steps.push(Pending {
            label: format!("test solver {name}"),
            value: json!({"status": r.status, "body": short(&r.body)}),
            window: Some((None, from, mark())),
        });
    }
    for &(_, addr, fault) in SOLVERS {
        put_solver(addr, fault);
    }
    steps.push(Pending {
        label: "ids".into(),
        value: json!({"solvers": solver_ids.iter().map(|(n, id)| json!([n, id])).collect::<Vec<_>>(), "tags": tags}),
        window: None,
    });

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
    steps.extend(mixed(&key, &pschema, &ischema, &mut tags));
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
        eprintln!(
            "{:<32} site {site:>2} solver {solver:>2}  {}",
            s["label"].as_str().unwrap_or(""),
            short(&s["answer"].to_string()).chars().take(110).collect::<String>()
        );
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
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare flare`", path.display())),
        )
        .expect("json")
    }

    pub(super) fn step<'a>(doc: &'a Value, label: &str) -> &'a Value {
        doc["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["label"] == label)
            .unwrap_or_else(|| panic!("no step {label}"))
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
        let names: Vec<String> =
            cases().iter().map(|c| format!("{}: ", c.site)).chain(["shareA: ".into(), "shareB: ".into()]).collect();
        list(&doc["steps"])
            .iter()
            .filter(|s| s["label"].as_str().is_some_and(|l| names.iter().any(|n| l.starts_with(n.as_str()))))
            .collect()
    }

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

    const TITLES: &[&str] = &[
        "<title>Just a moment...</title>",
        "<title>Attention Required! | Cloudflare</title>",
        "<title>DDoS-Guard</title>",
    ];

    fn detects(rule: Detect, v: &Variant) -> bool {
        let header = |n: &str| v.2.iter().find(|h| h.0.eq_ignore_ascii_case(n)).map(|h| h.1.to_ascii_lowercase());
        let server =
            header("server").is_some_and(|s| matches!(s.as_str(), "cloudflare" | "cloudflare-nginx" | "ddos-guard"));
        let status = matches!(v.1, 403 | 503);
        let titled = TITLES.iter().any(|t| v.3.contains(t));
        match rule {
            Detect::Prowlarr => status && server && titled,
            Detect::AnyServer => status && titled,
            Detect::AnyStatus => server && titled,
            Detect::CfMitigatedHeader => {
                header("cf-mitigated").as_deref() == Some("challenge") || (status && server && titled)
            }
            Detect::TextAnywhere => {
                status
                    && server
                    && ["Just a moment...", "Attention Required!", "DDoS-Guard"].iter().any(|t| v.3.contains(t))
            }
            Detect::AnyCloudflarePage => {
                status && server && (titled || v.3.contains("Cloudflare") || v.3.contains("cf-"))
            }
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
        for rule in [
            Detect::AnyServer,
            Detect::AnyStatus,
            Detect::CfMitigatedHeader,
            Detect::TextAnywhere,
            Detect::AnyCloudflarePage,
        ] {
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
                let at = own
                    .iter()
                    .position(|e| {
                        url.ends_with(e["uri"].as_str().unwrap_or("\0")) && e["status"] != 200 && e["status"] != 302
                    })
                    .unwrap_or_else(|| panic!("{}: no challenged request for {url}", s["label"]));
                let again = own.get(at + 1).unwrap_or_else(|| panic!("{}: not sent again", s["label"]));
                assert_eq!((&again["method"], &again["uri"]), (&own[at]["method"], &own[at]["uri"]), "{}", s["label"]);
                assert_eq!(again["user_agent"].as_str(), Some(SOLVER_UA), "{}", s["label"]);
                let sent = again["cookie"].as_str().unwrap_or("");
                assert!(
                    cookie.split("; ").all(|c| sent.split("; ").any(|x| x == c)),
                    "{}: sent {sent}, the solver's {cookie}",
                    s["label"]
                );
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
            assert_eq!(
                (own[0]["user_agent"].as_str(), own[0]["cookie"].as_str(), own[0]["status"].as_u64()),
                (Some(SOLVER_UA), Some(cookie), Some(200)),
                "{label}"
            );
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
        assert_eq!(
            (ua(first), first["cookie"].as_str(), first["status"].as_u64()),
            (SOLVER_UA, None, Some(403)),
            "{b}"
        );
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
            assert!(
                list(&add["solver"]).iter().all(|c| c["solver"] == SOLVERS[0].1 && c["outcome"] == "Challenge solved!"),
                "{add}"
            );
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
            assert_eq!(
                (mine[0]["request"]["cmd"].as_str(), mine[0]["request"]["url"].as_str()),
                (Some("request.get"), Some(ping.as_str())),
                "{add}"
            );
            if fault == "{}" {
                continue;
            }
            let failing = step(&doc, &format!("add solver {name}, failing"));
            assert_eq!(
                (failing["answer"]["status"].as_u64(), failing["answer"]["force_status"].as_u64()),
                (Some(400), Some(400)),
                "{failing}"
            );
            assert!(
                failing["answer"]["body"].as_str().is_some_and(|b| b.contains("Unable to connect to proxy")),
                "{failing}"
            );
        }
        for case in ["terr", "thang", "tdown", "tunsolv"] {
            let s = step(&doc, &format!("{case}: search 1"));
            assert_eq!(
                (s["answer"]["status"].as_u64(), s["answer"]["retry_after"].as_str()),
                (Some(429), Some("60")),
                "{s}"
            );
            assert!(s["answer"]["body"].as_str().is_some_and(|b| b.contains("Indexer is disabled till")), "{s}");
            let own = own(s);
            assert!(own.iter().all(|e| e["status"] == 403), "{case}: sent again after a failure: {s}");
            assert_eq!(own.len(), list(&s["solver"]).len(), "{case}: one call per challenged request");
        }
        let health = &step(&doc, "status")["answer"]["health"];
        let proxies =
            list(health).iter().find(|h| h["source"] == "IndexerProxyStatusCheck").expect("the proxies' health check");
        let m = proxies["message"].as_str().expect("message");
        assert!(
            m.starts_with("Indexer proxies unavailable due to failures: ")
                && ["fserr", "fshang", "fsdown"].iter().all(|n| m.contains(n))
                && !m.contains("fs,")
                && !m.ends_with(" fs"),
            "{m}"
        );
    }

    /// A site's own 429 without `Retry-After` backs Prowlarr's indexer off for an hour
    /// without a solver (`t429cf`), but for the ladder's first step (60 s) when the indexer is
    /// bound to a FlareSolverr, whatever the page (`v-cf429`: Cloudflare's; `v-plain429`: plain
    /// text); the solver is not called for either. dredgr keeps the hour for both (EXPLAINED
    /// `site-429-the-same-behind-a-solver`).
    #[test]
    fn a_sites_429_backs_off_by_whether_a_solver_is_bound() {
        let doc = golden();
        for (case, after) in [("t429cf", "3600"), ("v-cf429", "60"), ("v-plain429", "60")] {
            let s = step(&doc, &format!("{case}: search 1"));
            assert_eq!(
                (s["answer"]["status"].as_u64(), s["answer"]["retry_after"].as_str()),
                (Some(429), Some(after)),
                "{s}"
            );
            assert!(list(&s["solver"]).is_empty() && own(s).iter().all(|e| e["status"] == 429), "{s}");
        }
    }

    /// Who carries each mixed indexer, as recorded: the proxy address its requests to the site
    /// came through (None: straight) and the solver it called.
    pub(super) fn mixed_carriers(doc: &Value, case: &str) -> (Option<String>, Option<String>) {
        let mut via = std::collections::BTreeSet::new();
        let mut solvers = std::collections::BTreeSet::new();
        for label in ["add", "search 1", "grab"] {
            let s = step(doc, &format!("{case}: {label}"));
            for e in list(&s["site"]).iter().filter(|e| !e["via"].as_str().is_some_and(|v| v.starts_with("solver "))) {
                via.insert(e["via"].as_str().map(str::to_string));
            }
            for c in list(&s["solver"]) {
                assert_eq!(
                    c["uri"], "/v1",
                    "{case}: {label}: the call itself must go straight to the solver, not as an absolute URI through a proxy: {c}"
                );
                solvers.insert(c["solver"].as_str().expect("solver").to_string());
            }
            assert_eq!(s["answer"]["status"], if label == "add" { 201 } else { 200 }, "{case}: {label}: {s}");
        }
        assert_eq!(via.len(), 1, "{case}: through {via:?}");
        assert!(solvers.len() <= 1, "{case}: solvers {solvers:?}");
        (via.into_iter().next().flatten(), solvers.into_iter().next())
    }

    /// An indexer sharing tags with an HTTP proxy and a FlareSolverr is carried by both,
    /// whichever id is lower: every request to the site through the proxy (the one sent again
    /// after the call too), the solver called for the challenge, the call itself straight to
    /// the solver; of two solvers, the one of lower id.
    #[test]
    fn a_proxy_and_a_solver_carry_an_indexer_together() {
        let doc = golden();
        let ids = &step(&doc, "mixed ids")["answer"]["proxies"];
        let id = |n: &str| list(ids).iter().find(|p| p[0] == n).and_then(|p| p[1].as_u64()).expect("id");
        assert!(id(MIX_SOLVER_B.0) < id(MIX_PROXY.0) && id(MIX_PROXY.0) < id(MIX_SOLVER_A.0), "{ids}");
        let proxy = Some(MIX_PROXY.1.to_string());
        assert_eq!(mixed_carriers(&doc, "mixA"), (proxy.clone(), Some(MIX_SOLVER_A.1.into())));
        assert_eq!(mixed_carriers(&doc, "mixB"), (proxy, Some(MIX_SOLVER_B.1.into())));
        assert_eq!(mixed_carriers(&doc, "mixC"), (None, Some(MIX_SOLVER_B.1.into())));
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
                assert_eq!(
                    (call["method"].as_str(), call["uri"].as_str(), call["content_type"].as_str()),
                    (Some("POST"), Some("/v1"), Some("application/json")),
                    "{}: {call}",
                    s["label"]
                );
                assert!(call["user_agent"].as_str().is_some_and(|u| u.starts_with("Prowlarr/")), "{call}");
                let r = &call["request"];
                let url = r["url"].as_str().expect("url");
                let path = &url
                    [url.find("://").map(|i| i + 3).and_then(|i| url[i..].find('/').map(|j| i + j)).expect("a path")..];
                let asked = own
                    .iter()
                    .find(|e| e["uri"] == path)
                    .unwrap_or_else(|| panic!("{}: no request of Prowlarr's to {path}", s["label"]));
                let timeout =
                    if case_of(s).is_some_and(|c| c.tag == Some("fshang")) { HANG_TIMEOUT_S * 1000 } else { 60_000 };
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

/// `flare.json`'s Generic Torznab cases through dredgr's server in process: the
/// recorded site behind its check (the recorded challenge pages, the clearance cookie, the
/// solver's agent) and a solver that hands out what the mock's did (or fails as the case's
/// did), each case's steps as recorded; what dredgr sends the site and the solver held to the
/// rule Prowlarr's record shows. The Cardigann cases (JSON, a POST search, a login) and the adds
/// are replayed through the API below.
#[cfg(test)]
mod replay {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use dredgr_server::api::{Snapshot, State};
    use dredgr_server::config::{IndexerConfig, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use serde_json::{Value, json};

    use super::tests::{golden, list, own, step, steps_labelled};
    use super::{
        CLEARANCE, CLEARANCE_NEW, Case, HANG_TIMEOUT_S, SHARED_N, SOLVER_UA, SOLVERS, Shape, Step, VARIANTS, cases,
    };
    use crate::compare_newznab::page;
    use crate::compare_options::replay::{ask, limits};
    use crate::compare_options::{CAPS, TORRENT, item_links, site_page};

    /// An answer: status, headers, body.
    type Answer = (u16, Vec<(String, String)>, String);

    /// What a local server answers each request's head and body with.
    type Answering = Arc<dyn Fn(&str, &[u8]) -> Option<Answer> + Send + Sync>;

    /// A request the site got: method, target, user agent, cookie, the status it answered.
    #[derive(Clone, Debug)]
    struct Hit {
        method: String,
        target: String,
        ua: String,
        cookie: String,
        status: u16,
    }

    /// The case's site behind the check: Generic Torznab (caps, the page, the files), or the
    /// Cardigann sites the mock plays for the case's definition copy: a JSON API (GET or POST)
    /// and its files, or the same behind a form login (its session cookie set by the login,
    /// asked for by the API, the files and the logged-in pages; without it a redirect to the
    /// login page, as `login::cookie_site`).
    struct Site {
        shape: Shape,
        base: Mutex<String>,
        challenge: Option<&'static super::Variant>,
        /// The check lifted (the shared host's adds).
        open: Mutex<bool>,
        clearance: Mutex<&'static str>,
        unsolvable: bool,
        hits: Mutex<Vec<Hit>>,
    }

    /// The JSON API's page of `n` releases (`dredgrbenchjson`'s fields).
    fn json_page(n: u32) -> String {
        let rows: Vec<Value> = (1..=n).map(|i| json!({"id": i, "name": format!("Flare Release {i} 1080p"), "category_id": 1 + i % 2, "info_hash": format!("{i:040x}"), "size": 1000 * i, "seeders": i, "leechers": 1, "completed": 2, "created_unix": 1_763_000_000 + i, "freeleech": 0})).collect();
        json!({"data": rows}).to_string()
    }

    impl Site {
        fn answer(&self, method: &str, target: &str, ua: &str, cookie: &str, body: &[u8]) -> Answer {
            let clearance = *self.clearance.lock().unwrap();
            if let Some(v) = self.challenge.filter(|_| !*self.open.lock().unwrap())
                && !(ua == SOLVER_UA && cookie.split("; ").any(|c| c == clearance))
            {
                return (v.1, v.2.iter().map(|(k, val)| (k.to_string(), val.to_string())).collect(), v.3.to_string());
            }
            let path = target.split('?').next().unwrap_or("");
            match self.shape {
                Shape::Torznab if target.ends_with("api?t=caps") => (200, Vec::new(), page(CAPS)),
                Shape::Torznab if target.contains("/dl/") => (200, Vec::new(), TORRENT.to_string()),
                Shape::Torznab => (200, Vec::new(), site_page(&self.base.lock().unwrap())),
                Shape::Json | Shape::JsonPost => match path {
                    "/api/torrents" => (200, vec![("Content-Type".into(), "application/json".into())], json_page(3)),
                    p if p.starts_with("/download/") => (200, Vec::new(), TORRENT.to_string()),
                    _ => (404, Vec::new(), String::new()),
                },
                Shape::Login => {
                    let session = cookie.split("; ").any(|c| c == crate::compare_proxy::LOGIN_COOKIE);
                    let to = |l: &str| (302, vec![("Location".to_string(), l.to_string())], String::new());
                    match (method, path) {
                        ("POST", "/takelogin.php") if body == b"username=alice&password=secret&keeplogged=1" => {
                            let (name, value) = crate::compare_proxy::LOGIN_COOKIE.split_once('=').expect("a cookie");
                            (
                                302,
                                vec![
                                    ("Location".into(), "welcome.php".into()),
                                    ("Set-Cookie".into(), format!("{name}={value}; path=/")),
                                ],
                                String::new(),
                            )
                        }
                        ("POST", "/takelogin.php") => {
                            (200, Vec::new(), "<div class=\"error\">Wrong password</div>".into())
                        }
                        ("GET", "/login.php") => {
                            (200, Vec::new(), "<html><body><form action=\"takelogin.php\"></form></body></html>".into())
                        }
                        _ if !session => to("login.php?returnto=%2Findex.php"),
                        ("GET", "/index.php" | "/welcome.php") => {
                            (200, Vec::new(), "<html><body><a href=\"logout.php\">Logout</a></body></html>".into())
                        }
                        ("GET", "/api/torrents") => {
                            (200, vec![("Content-Type".into(), "application/json".into())], json_page(5))
                        }
                        ("GET", p) if p.starts_with("/download/") => (200, Vec::new(), TORRENT.to_string()),
                        _ => (404, Vec::new(), String::new()),
                    }
                }
            }
        }
    }

    /// The case's solver: the mock's answers, or its fault (changed as the
    /// recording changed the mock's).
    struct Solver {
        fault: Mutex<&'static str>,
        site: Arc<Site>,
        calls: Mutex<Vec<Value>>,
    }

    impl Solver {
        /// The answer, or None: no answer (closed, or hanging when `hang`).
        fn answer(&self, body: &[u8]) -> Option<Answer> {
            let cmd: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            self.calls.lock().unwrap().push(cmd.clone());
            let error = || {
                Some((500, Vec::new(), json!({"status": "error", "message": "Error: Error solving the challenge. Timeout after 60.0 seconds."}).to_string()))
            };
            let fault = *self.fault.lock().unwrap();
            if fault.contains("error") || self.site.unsolvable {
                return error();
            }
            if fault.contains("hang") || fault.contains("close") {
                return None;
            }
            if cmd["cmd"] == "sessions.list" {
                return Some((200, Vec::new(), json!({"status": "ok", "message": "", "sessions": []}).to_string()));
            }
            let url = cmd["url"].as_str().unwrap_or("");
            let post = cmd["postData"].as_str();
            let mut jar = vec![self.site.clearance.lock().unwrap().to_string()];
            let (_, headers, _) = self.site.answer(
                if post.is_some() { "POST" } else { "GET" },
                path(url),
                SOLVER_UA,
                &jar.join("; "),
                post.unwrap_or("").as_bytes(),
            );
            jar.extend(
                headers
                    .iter()
                    .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                    .filter_map(|(_, v)| v.split(';').next())
                    .map(str::to_string),
            );
            let cookies: Vec<Value> =
                jar.iter().filter_map(|c| c.split_once('=')).map(|(n, v)| json!({"name": n, "value": v})).collect();
            let solution = json!({"url": url, "status": 200, "headers": {}, "response": "", "cookies": cookies, "userAgent": SOLVER_UA});
            Some((
                200,
                Vec::new(),
                json!({"status": "ok", "message": "Challenge solved!", "solution": solution}).to_string(),
            ))
        }
    }

    fn header(head: &str, name: &str) -> String {
        head.lines()
            .find_map(|l| {
                l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
            })
            .unwrap_or_default()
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
            shape: c.shape,
            base: Mutex::default(),
            challenge: c.challenge.map(|n| VARIANTS.iter().find(|v| v.0 == n).expect("variant")),
            open: Mutex::new(false),
            clearance: Mutex::new(CLEARANCE),
            unsolvable: c.unsolvable,
            hits: Mutex::default(),
        });
        let s = Arc::clone(&site);
        let addr = serve(
            Arc::new(move |head, body| {
                let method = head.split(' ').next().unwrap_or("").to_string();
                let target = head.split(' ').nth(1).unwrap_or("").to_string();
                let (ua, cookie) = (header(head, "user-agent"), header(head, "cookie"));
                let (status, headers, body) = s.answer(&method, &target, &ua, &cookie, body);
                s.hits.lock().unwrap().push(Hit { method, target, ua, cookie, status });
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
        let solver = Arc::new(Solver { fault: Mutex::new(fault), site: Arc::clone(site), calls: Mutex::default() });
        let s = Arc::clone(&solver);
        let addr = serve(Arc::new(move |_, body| s.answer(body)), fault.contains("hang")).await;
        let timeout = Duration::from_secs(if tag == "fshang" { HANG_TIMEOUT_S } else { 60 });
        Some((solver, dredgr_server::solver::Solver { url: format!("http://{addr}/"), timeout }))
    }

    fn indexer(
        id: u32,
        name: &str,
        base: &str,
        solver: Option<dredgr_server::solver::Solver>,
        shared: &dredgr_server::proxy::Shared,
    ) -> Arc<Indexer> {
        let generic = TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        let cfg = IndexerConfig {
            id,
            name: name.into(),
            definition: None,
            torznab: Some(generic),
            native: None,
            newznab: None,
            base_url: base.trim_end_matches('/').to_string(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        Arc::new(Indexer::with_limits(cfg, limits()).globally(shared.clone()).solving(solver))
    }

    fn state(indexers: Vec<Arc<Indexer>>) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(30).into(),
            config: dredgr_server::store::Current::new(Snapshot {
                indexers: indexers.into_iter().map(|ix| (ix.id, ix)).collect(),
            }),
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
    /// and what the site was sent; the differences. `kept`: the indexer holds the solver's
    /// cookies from its test, where Prowlarr's saved indexer did not have its add's.
    fn compare(
        label: &str,
        theirs: &Value,
        hits: &[Hit],
        calls: &[Value],
        timeout_ms: u64,
        first_agent: bool,
        kept: bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let their_calls = list(&theirs["solver"]);
        let their_paths: Vec<&str> =
            their_calls.iter().filter_map(|c| c["request"]["url"].as_str()).map(path).collect();
        // Called where Prowlarr called, as often or less (its cookies kept), never more;
        // not at all where the cookies kept from the test got every request past the check.
        let passed =
            kept && calls.is_empty() && !hits.is_empty() && hits.iter().all(|h| h.status == 200 || h.status == 302);
        if (their_calls.is_empty() != calls.is_empty() && !passed) || calls.len() > their_calls.len() {
            out.push(format!(
                "{label}: solver calls: prowlarr {their_paths:?} | dredgr {:?}",
                calls.iter().map(|c| c["url"].as_str().map(path)).collect::<Vec<_>>()
            ));
        }
        // Each call as Prowlarr's for the same page: the command, a POST's form and its type,
        // `proxy`; the URL the case's site's, `maxTimeout` the solver's timeout.
        for c in calls {
            let url = c["url"].as_str().unwrap_or("");
            let want =
                their_calls.iter().map(|t| &t["request"]).find(|t| t["url"].as_str().map(path) == Some(path(url))).map(
                    |t| {
                        let mut w = t.clone();
                        w["url"] = json!(url);
                        w["maxTimeout"] = json!(timeout_ms);
                        w
                    },
                );
            if want.as_ref() != Some(c) {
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
                    Some(next)
                        if solved
                            && next.target == h.target
                            && (next.ua != SOLVER_UA || !next.cookie.contains("cf_clearance=")) =>
                    {
                        out.push(format!("{label}: sent again without the solver's agent and cookie: {next:?}"))
                    }
                    Some(next) if !solved && next.target == h.target => {
                        out.push(format!("{label}: sent again after a failed call: {next:?}"))
                    }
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
        let never_asked = calls.is_empty() && their_calls.is_empty();
        if never_asked
            && hits.iter().any(|h| h.ua == SOLVER_UA)
            && theirs_own.iter().all(|e| e["user_agent"] != SOLVER_UA)
        {
            out.push(format!("{label}: the solver's agent sent where Prowlarr sent its own: {hits:?}"));
        }
        out
    }

    /// The call Prowlarr's rule makes for its own challenged request `e` (as
    /// `tests::the_solver_is_asked_for_the_challenged_request` reads the recording), with the
    /// case's URL and timeout.
    fn implied_call(e: &Value, url: &str, timeout_ms: u64) -> Value {
        let mut want = json!({"cmd": "request.get", "maxTimeout": timeout_ms, "proxy": {}, "url": url});
        if e["method"] == "POST" {
            want["cmd"] = json!("request.post");
            want["postData"] = json!(e["body"].as_str().unwrap_or(""));
            want["headers"] = json!({"contentType": "application/x-www-form-urlencoded"});
        }
        want
    }

    /// Where Prowlarr's answer was the site's, dredgr's is the same: searches with as many
    /// releases, grabs with the file; where Prowlarr's failed, dredgr's fails the same way: the
    /// status and `Retry-After` (a failing solver's search answered 429 with
    /// `Retry-After` 60, the indexer in back-off, as any failing site's).
    fn same_answer(label: &str, theirs: &Value, answer: (u16, usize), retry_after: Option<&str>) -> Option<String> {
        let (status, n) = (
            theirs["answer"]["status"].as_u64(),
            theirs["answer"]["items"].as_u64().or_else(|| theirs["answer"]["torrent"].as_bool().map(u64::from)),
        );
        let ok = (u64::from(answer.0), u64::try_from(answer.1).ok()) == (200, n);
        match status {
            Some(200) if !ok => Some(format!("{label}: prowlarr 200 with {n:?} | dredgr {answer:?}")),
            Some(s)
                if s != 200 && (s, theirs["answer"]["retry_after"].as_str()) != (u64::from(answer.0), retry_after) =>
            {
                Some(format!(
                    "{label}: prowlarr {s} retry-after {} | dredgr {answer:?} retry-after {retry_after:?}",
                    theirs["answer"]["retry_after"]
                ))
            }
            _ => None,
        }
    }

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
            let (label, answer, retry_after) = match st {
                Step::Rotate => {
                    *site.clearance.lock().unwrap() = CLEARANCE_NEW;
                    continue;
                }
                Step::Search => {
                    searches += 1;
                    let got = ask(&s, "/1/api?t=search&q=x&apikey=k").await;
                    links = item_links(&got.body);
                    (format!("{}: search {searches}", c.site), (got.status, links.len()), got.retry_after)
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
                    (format!("{}: grab", c.site), (got.status, usize::from(got.body == TORRENT)), got.retry_after)
                }
            };
            // As Prowlarr's run: the next step after the host's spacing, past the search's
            // sharing of a finished run (2 s).
            tokio::time::sleep(super::SETTLE).await;
            let theirs = if *st == Step::Grab { steps_labelled(&doc, &label)[grabs - 1] } else { step(&doc, &label) };
            let hits = std::mem::take(&mut *site.hits.lock().unwrap());
            let calls = solver.as_ref().map(|s| std::mem::take(&mut *s.0.calls.lock().unwrap())).unwrap_or_default();
            out.extend(compare(&label, theirs, &hits, &calls, timeout_ms, false, false));
            out.extend(same_answer(&label, answered_as(&doc, &c, theirs), answer, retry_after.as_deref()));
        }
        out
    }

    /// The answer dredgr gives where Prowlarr gave `theirs`: Prowlarr's own, but for a site's
    /// 429 without `Retry-After` on an indexer bound to a solver, which dredgr answers as
    /// Prowlarr answered it without one (`t429cf`: the hour; EXPLAINED
    /// `site-429-the-same-behind-a-solver`).
    fn answered_as<'a>(doc: &'a Value, c: &Case, theirs: &'a Value) -> &'a Value {
        let limited = c
            .challenge
            .and_then(|n| VARIANTS.iter().find(|v| v.0 == n))
            .is_some_and(|v| v.1 == 429 && !v.2.iter().any(|h| h.0.eq_ignore_ascii_case("retry-after")));
        if limited && c.tag.is_some() && theirs["label"].as_str().is_some_and(|l| l.ends_with(": search 1")) {
            step(doc, "t429cf: search 1")
        } else {
            theirs
        }
    }

    /// The shared host: two indexers bound to the solver on one site, searched A, B, A.
    async fn shared_host(doc: Arc<Value>) -> Vec<String> {
        let c = super::case("shareA", SHARED_N, Shape::Torznab, Some("cf403"), Some("fs"), &[]);
        let (site, base) = start_site(&c).await;
        let (solver, config) = start_solver(&c, &site).await.expect("a solver");
        let shared = dredgr_server::proxy::Shared::default();
        let s = state(vec![
            indexer(1, "shareA", &base, Some(config.clone()), &shared),
            indexer(2, "shareB", &base, Some(config), &shared),
        ]);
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
            out.extend(compare(&label, theirs[i], &hits, &calls, 60_000, true, false));
        }
        out
    }

    /// A dredgr in process with a store under `dir/data`, as `native`'s fixtures build it, its
    /// catalogue the definition copies `(name, text)` written to `dir/defs` first.
    fn stored_state(dir: &std::path::Path, copies: &[(String, String)]) -> (Arc<State>, dredgr_server::store::Store) {
        let defs = dir.join("defs");
        std::fs::create_dir_all(&defs).expect("defs");
        for (name, text) in copies {
            std::fs::write(defs.join(format!("{name}.yml")), text).expect("write definition");
        }
        let data = dir.join("data");
        let store = dredgr_server::store::Store::open(&data).expect("store");
        let system = dredgr_server::api::System {
            catalogue: Arc::new(dredgr_server::catalogue::Catalogue::new(vec![defs])),
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: data,
            ..Default::default()
        };
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(30).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
        (state, store)
    }

    /// The native API asked in process: status and JSON answer.
    async fn native(state: &Arc<State>, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        use http_body_util::BodyExt as _;
        let mut req = hyper::Request::builder()
            .method(method)
            .uri(format!("/dredgr/v1{path}"))
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k");
        if body.is_some() {
            req = req.header("Content-Type", "application/json");
        }
        let req = req
            .body(http_body_util::Full::new(hyper::body::Bytes::from(body.map(|b| b.to_string()).unwrap_or_default())))
            .expect("request");
        let answer = dredgr_server::api::handle(Arc::clone(state), req).await;
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// A Cardigann case through the API: its solver (when its indexer has one) added as a
    /// proxy with a tag of the case's own, the indexer added on its definition copy with that
    /// tag (tested before it is saved, as Prowlarr's add; one without a solver refused, then
    /// saved with `forceSave` and its test action run), then its steps as recorded; the
    /// differences.
    async fn cardigann(
        doc: Arc<Value>,
        state: Arc<State>,
        c: Case,
        site: Arc<Site>,
        base: String,
        name: String,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let solver = start_solver(&c, &site).await;
        let mut tags = Vec::new();
        if let Some((mock, config)) = &solver {
            let (st, tag) = native(&state, "POST", "/tags", Some(json!({"label": c.mock_site().to_lowercase()}))).await;
            assert_eq!(st, 201, "{tag}");
            tags.push(tag["id"].clone());
            let (st, made) = native(
                &state,
                "POST",
                "/proxies",
                Some(
                    json!({"name": format!("fs-{}", c.site), "kind": "flaresolverr", "url": config.url, "tags": tags}),
                ),
            )
            .await;
            assert_eq!(st, 201, "{}: the solver: {made}", c.site);
            // Its own test before the save, and nothing else (EXPLAINED `solver-test-without-a-page`).
            assert_eq!(
                std::mem::take(&mut *mock.calls.lock().unwrap()),
                [json!({"cmd": "sessions.list"})],
                "{}: the solver's test",
                c.site
            );
        }
        let mut body = json!({"name": c.site, "kind": "definition", "definition": name, "baseUrl": base, "tags": tags});
        if c.shape == Shape::Login {
            body["settings"] = json!([{"name": "username", "value": "alice"}, {"name": "password", "value": "secret"}]);
        }
        let timeout_ms = solver.as_ref().map_or(0, |s| u64::try_from(s.1.timeout.as_millis()).expect("ms"));
        let take = || {
            let hits = std::mem::take(&mut *site.hits.lock().unwrap());
            let calls = solver.as_ref().map(|s| std::mem::take(&mut *s.0.calls.lock().unwrap())).unwrap_or_default();
            (hits, calls)
        };

        // The add: tested before it is saved, as Prowlarr's, but as the indexer will be bound
        // (EXPLAINED `solver-for-the-indexer-being-added`): past the check through its own
        // solver, each call as Prowlarr's for that page; without one, it fails at the check and
        // is refused, then saved untested and its test action run (it backs the indexer off).
        let (st, made) = native(&state, "POST", "/indexers", Some(body.clone())).await;
        let theirs = step(&doc, &format!("{}: add", c.site));
        let (hits, calls) = take();
        let label = format!("{}: add's test", c.site);
        let id = match &solver {
            Some(_) => made["id"].as_u64().unwrap_or(0),
            None => {
                let (forced, made) = native(&state, "POST", "/indexers?forceSave=true", Some(body)).await;
                assert_eq!(forced, 201, "{}: {made}", c.site);
                made["id"].as_u64().expect("id")
            }
        };
        match &solver {
            Some(_) => {
                if st != 201 || !hits.iter().any(|h| h.status == 200 && h.target.contains("api/torrents")) {
                    out.push(format!("{label}: {st} {made}, {hits:?}"));
                }
                // The calls Prowlarr made while adding; where it made none (the POST search
                // with an empty form: its add failed before calling, `cpost: add`), the calls
                // its rule makes for the requests the check answered.
                let mut theirs = theirs.clone();
                if list(&theirs["solver"]).is_empty() {
                    let base = base.trim_end_matches('/');
                    let implied: Vec<Value> = own(&theirs).iter().filter(|e| e["status"] == 403).map(|e| json!({"request": implied_call(e, &format!("{base}{}", e["uri"].as_str().unwrap_or("")), timeout_ms), "outcome": "Challenge solved!"})).collect();
                    theirs["solver"] = json!(implied);
                }
                out.extend(compare(&label, &theirs, &hits, &calls, timeout_ms, false, false));
            }
            None => {
                let (_, test) = native(&state, "POST", &format!("/indexers/{id}/test"), None).await;
                let (test_hits, test_calls) = take();
                let refused = st == 400 && made["detail"].as_str().is_some_and(|d| d.contains("test failed"));
                if !refused
                    || test["ok"] != false
                    || !calls.is_empty()
                    || !test_calls.is_empty()
                    || hits.iter().chain(&test_hits).any(|h| h.status == 200)
                {
                    out.push(format!("{label}: without a solver: {st} {made}, {test}, {hits:?}, {test_hits:?}"));
                }
            }
        }

        let (mut searches, mut grabs) = (0, 0);
        let mut links: Vec<Option<String>> = Vec::new();
        for st in c.steps {
            let (label, answer, retry_after) = match st {
                Step::Rotate => unreachable!("no Cardigann case rotates"),
                Step::Search => {
                    searches += 1;
                    let got = ask(&state, &format!("/{id}/api?t=search&q=x&apikey=k")).await;
                    links = item_links(&got.body);
                    (format!("{}: search {searches}", c.site), (got.status, links.len()), got.retry_after)
                }
                Step::Grab => {
                    grabs += 1;
                    let Some(Some(link)) = links.first() else {
                        out.push(format!("{}: no release to grab", c.site));
                        continue;
                    };
                    let got = ask(&state, link.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                    (
                        format!("{}: grab", c.site),
                        (got.status, usize::from(got.body == super::super::compare_options::TORRENT)),
                        got.retry_after,
                    )
                }
            };
            tokio::time::sleep(super::SETTLE).await;
            let theirs = if *st == Step::Grab { steps_labelled(&doc, &label)[grabs - 1] } else { step(&doc, &label) };
            let (hits, calls) = take();
            // The search's method as Prowlarr's (the POST variant's form sent as a form), where
            // dredgr sent it.
            let theirs_method = own(theirs)
                .iter()
                .find(|e| e["uri"].as_str().is_some_and(|u| u.contains("api/torrents")))
                .and_then(|e| e["method"].as_str());
            let ours_method = hits.iter().find(|h| h.target.contains("api/torrents")).map(|h| h.method.as_str());
            if *st == Step::Search && ours_method.is_some() && theirs_method != ours_method {
                out.push(format!("{label}: method prowlarr {theirs_method:?} | dredgr {ours_method:?}"));
            }
            out.extend(compare(&label, theirs, &hits, &calls, timeout_ms, false, solver.is_some()));
            out.extend(same_answer(&label, theirs, answer, retry_after.as_deref()));
        }
        out
    }

    /// The Cardigann cases (a JSON API, its search as a POST, a form login, one
    /// without a solver) through dredgr's API in process, side by side.
    #[tokio::test]
    async fn the_cardigann_cases_and_adds_through_the_api_by_the_rule() {
        let doc = Arc::new(golden());
        let dir = std::env::temp_dir().join(format!("dredgr-flare-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let all: Vec<Case> = cases().into_iter().filter(|c| c.shape != Shape::Torznab).collect();
        assert_eq!(all.iter().map(|c| c.site).collect::<Vec<_>>(), ["cjson", "cnone", "cpost", "clogin"]);
        let (mut ready, mut copies) = (Vec::new(), Vec::new());
        for c in all {
            let (site, base) = start_site(&c).await;
            let (name, text) = super::definition_copy(&c, &base).expect("a Cardigann case");
            copies.push((name.clone(), text));
            ready.push((c, site, base, name));
        }
        let (state, store) = stored_state(&dir, &copies);
        let mut runs = Vec::new();
        for (c, site, base, name) in ready {
            runs.push(tokio::spawn(cardigann(Arc::clone(&doc), Arc::clone(&state), c, site, base, name)));
        }
        let mut diffs = Vec::new();
        for r in runs {
            diffs.extend(r.await.expect("case"));
        }
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(diffs.is_empty(), "{} differences:\n{}", diffs.len(), diffs.join("\n"));
    }

    /// The recorded solvers through the API in process, each played by a local solver
    /// with its fault: added while failing, refused where Prowlarr refused it (its `forceSave`
    /// differs: EXPLAINED `solver-test-without-a-page`, `native::tests`); added while working,
    /// saved; made to fail, its test fails; the health check then names the solvers Prowlarr's
    /// named, and only those (EXPLAINED `proxies-failing-from-use`).
    #[tokio::test]
    async fn failing_solvers_as_recorded() {
        let doc = Arc::new(golden());
        let dir = std::env::temp_dir().join(format!("dredgr-flare-solvers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (state, store) = stored_state(&dir, &[]);
        let (site, _) = start_site(&cases()[0]).await;
        let mut runs = Vec::new();
        for &(name, _, fault) in SOLVERS {
            let (doc, state, site) = (Arc::clone(&doc), Arc::clone(&state), Arc::clone(&site));
            runs.push(tokio::spawn(async move {
                let solver = Arc::new(Solver { fault: Mutex::new(fault), site, calls: Mutex::default() });
                let s = Arc::clone(&solver);
                let addr = serve(Arc::new(move |_, body| s.answer(body)), fault.contains("hang")).await;
                let timeout = if name == "fshang" { HANG_TIMEOUT_S } else { 60 };
                let item = json!({"name": name, "kind": "flaresolverr", "url": format!("http://{addr}/"), "timeoutSeconds": timeout});
                let mut out = Vec::new();
                if fault != "{}" {
                    let theirs = &step(&doc, &format!("add solver {name}, failing"))["answer"];
                    let (st, body) = native(&state, "POST", "/proxies", Some(item.clone())).await;
                    if Some(u64::from(st)) != theirs["status"].as_u64() {
                        out.push(format!("add solver {name}, failing: prowlarr {} | dredgr {st} {body}", theirs["status"]));
                    }
                }
                *solver.fault.lock().unwrap() = "{}";
                let theirs = &step(&doc, &format!("add solver {name}"))["answer"];
                let (st, body) = native(&state, "POST", "/proxies", Some(item)).await;
                if Some(u64::from(st)) != theirs["status"].as_u64() {
                    out.push(format!("add solver {name}: prowlarr {} | dredgr {st} {body}", theirs["status"]));
                }
                *solver.fault.lock().unwrap() = fault;
                let (st, tested) = native(&state, "POST", &format!("/proxies/{}/test", body["id"]), None).await;
                if (st, tested["ok"].as_bool()) != (200, Some(fault == "{}")) {
                    out.push(format!("test solver {name} ({fault}): {st} {tested}"));
                }
                out
            }));
        }
        let mut diffs = Vec::new();
        for r in runs {
            diffs.extend(r.await.expect("solver"));
        }
        let (_, checks) = native(&state, "GET", "/health/checks", None).await;
        let ours: std::collections::BTreeSet<String> = list(&checks)
            .iter()
            .filter(|c| c["check"] == "proxiesFailing")
            .flat_map(|c| list(&c["proxies"]).to_vec())
            .filter_map(|id| {
                state
                    .system
                    .proxies
                    .lock()
                    .unwrap()
                    .all()
                    .iter()
                    .find(|p| Some(u64::from(p.id)) == id.as_u64())
                    .map(|p| p.name.clone())
            })
            .collect();
        let health = &step(&doc, "status")["answer"]["health"];
        let message = list(health)
            .iter()
            .find(|h| h["source"] == "IndexerProxyStatusCheck")
            .and_then(|h| h["message"].as_str())
            .unwrap_or("");
        let theirs: std::collections::BTreeSet<String> = message
            .split_once(": ")
            .map(|(_, names)| names.split(", ").map(str::to_string).collect())
            .unwrap_or_default();
        if ours != theirs {
            diffs.push(format!("proxies failing: prowlarr {theirs:?} | dredgr {ours:?} ({checks})"));
        }
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(diffs.is_empty(), "{} differences:\n{}", diffs.len(), diffs.join("\n"));
    }

    /// dredgr's binding of the recorded proxy and solvers (their ids and tags) gives each mixed
    /// indexer the proxy and solver Prowlarr's carried it with.
    #[test]
    fn the_mixed_binding_as_recorded() {
        use dredgr_server::proxy::{Configured, Kind, Proxies, Proxy, Via};
        let doc = golden();
        let added: Vec<&Value> = list(&doc["steps"])
            .iter()
            .filter(|s| {
                s["label"].as_str().is_some_and(|l| {
                    [super::MIX_SOLVER_A.0, super::MIX_SOLVER_B.0, super::MIX_PROXY.0]
                        .iter()
                        .any(|n| l == format!("add {n}"))
                })
            })
            .collect();
        assert_eq!(added.len(), 3);
        let all: Vec<Configured> = added
            .iter()
            .map(|s| {
                let name = s["label"].as_str().expect("label").trim_start_matches("add ");
                let via = if name == super::MIX_PROXY.0 {
                    Via::Proxy(Proxy {
                        kind: Kind::Http,
                        host: super::MIX_PROXY.1.into(),
                        port: 18200,
                        username: String::new(),
                        password: String::new(),
                    })
                } else {
                    let addr =
                        if name == super::MIX_SOLVER_A.0 { super::MIX_SOLVER_A.1 } else { super::MIX_SOLVER_B.1 };
                    Via::Solver(dredgr_server::solver::Solver {
                        url: format!("http://{addr}:18100/"),
                        timeout: Duration::from_secs(60),
                    })
                };
                let tags = s["answer"]["tags"]
                    .as_array()
                    .expect("tags")
                    .iter()
                    .map(|t| u32::try_from(t.as_u64().expect("tag")).expect("u32"))
                    .collect();
                Configured {
                    id: u32::try_from(s["answer"]["id"].as_u64().expect("id")).expect("u32"),
                    name: name.into(),
                    via,
                    tags,
                    indexers: Vec::new(),
                    source: Default::default(),
                }
            })
            .collect();
        let proxies = Proxies::new(all);
        let tag_ids = &step(&doc, "mixed ids")["answer"]["tags"];
        for c in super::mixed_cases() {
            let tag = u32::try_from(tag_ids[c.site].as_u64().expect("tag")).expect("u32");
            let by = proxies.carriage(1, &[tag]);
            let (via, solver) = super::tests::mixed_carriers(&doc, c.site);
            assert_eq!(by.proxy.map(|p| p.host), via, "{}", c.site);
            assert_eq!(by.solver.map(|s| s.url), solver.map(|a| format!("http://{a}:18100/")), "{}", c.site);
        }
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
