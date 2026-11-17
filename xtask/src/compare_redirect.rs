//! `cargo xt compare redirect`: what the pinned Prowlarr does with an indexer's `redirect` option
//! (RD-a1, D-189): the default and `supportsRedirect` of every kind in its schema, then for a
//! Generic Torznab, a Newznab, a public Cardigann and a cookie-login Cardigann indexer, each with
//! redirect off and on: the feed's links and where each one leads when grabbed (Prowlarr's
//! answer, its `Location`, and the site's requests meanwhile), magnets and prefer magnet included;
//! last, whether grabs that are only redirected count against a grab limit.
//!
//! Sites on the mock: the Torznab one serves `rig/pages/tz-magnets.xml` (files and magnets), the
//! Newznab one `rig/pages/nz-items.xml` (nzb files, a torrent, a relative link), the Cardigann
//! ones the mock's generated JSON pages (`dredgrbenchjson`, public; `dredgrlogincookie`, its
//! pages and files only with the session cookie). Written to
//! `verify/golden/<prowlarr>/redirect/redirect.json`, replayed by `cargo test -p xtask
//! compare_redirect`. Loopback only, inside the rig namespace (~2 min).

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, feed_items, install_defs, kept_headers, mock, scrub_key};
use crate::compare_newznab::{RSS, page};
use crate::compare_options::item_links;
use crate::compare_sync::{SITE_KEY, set_field};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// The session cookie of the login site, and the cookie the indexer is given.
pub const COOKIE: &str = "sid=redirect1";

/// An nzb file as the Newznab site serves it.
pub const NZB: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\"><file subject=\"a\"><segments><segment bytes=\"1\" number=\"1\">a@b</segment></segments></file></nzb>\n";

/// The indexers: (site, kind, definition or implementation, the release links grabbed by index).
pub const INDEXERS: &[(&str, &str, &str, &[usize])] = &[
    ("rdtz", "torznab", "Torznab", &[0, 1, 2, 3, 4]),
    ("rdnz", "newznab", "Newznab", &[0, 1, 2, 5]),
    ("rdpub", "cardigann", "dredgrbenchjson", &[0, 1]),
    ("rdlogin", "cardigann", "dredgrlogincookie", &[0, 1]),
];

/// The grab-limit site and indexer: a second Generic Torznab indexer, redirect on, 2 grabs an hour.
pub const LIMIT_SITE: &str = "rdlim";
pub const GRAB_LIMIT: u64 = 2;

/// The site's address: its own loopback address (no other xtask uses 127.0.17.x), so Prowlarr's
/// per-host spacing never makes one site's request wait for another's.
pub fn site_url(site: &str) -> String {
    let n = INDEXERS.iter().position(|i| i.0 == site).unwrap_or(INDEXERS.len()) + 1;
    format!("http://127.0.17.{n}:{}/site/{site}/", rig::MOCK_PORT)
}

/// The Newznab page with its links on `base`; the first release's link carries a query.
pub fn nz_page(base: &str) -> String {
    page("nz-items.xml").replace("aaaa1.nzb&amp;i=1&amp;r=x", "aaaa1.nzb?i=1&amp;r=x").replace("http://usenet.invalid/", base)
}

fn site_config(site: &str, kind: &str) -> Value {
    let base = site_url(site);
    match kind {
        // `tz-magnets.xml` on `base`, its files, caps.
        "torznab" => crate::compare_limits::site_config(&base, false),
        "newznab" => {
            let mut routes = vec![json!({"path": "api", "query": format!("t=caps&apikey={SITE_KEY}"), "content_type": "application/xml", "body": page("nzcaps-main.xml")})];
            for n in 1..=12 {
                for ext in ["nzb", "torrent"] {
                    let (ct, body) = if ext == "nzb" { ("application/x-nzb", NZB) } else { ("application/x-bittorrent", crate::compare_options::TORRENT) };
                    routes.push(json!({"path": format!("getnzb/aaaa{n}.{ext}"), "content_type": ct, "body": body}));
                }
            }
            json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": nz_page(&base)}})
        }
        _ if site == "rdlogin" => json!({
            "kind": "json", "total": 3, "record": true,
            "session": {"cookie": COOKIE, "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Findex.php"]]}},
            "routes": [{"method": "GET", "path": "index.php", "needs_session": true, "body": "<a href=\"logout.php\">Logout</a>"}],
        }),
        _ => json!({"kind": "json", "total": 3, "record": true}),
    }
}

/// The site's requests in the mock's log: method, URI, status, and whether it carried the
/// session cookie.
fn upstream(site: &str) -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == site)
        .map(|e| {
            let cookie = e["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("cookie")) && kv[1].as_str().is_some_and(|v| v.contains(COOKIE))));
            json!({"method": e["method"], "uri": e["uri"], "status": e["status"], "cookie": cookie})
        })
        .collect()
}

/// A link Prowlarr handed out, its parts that change per run replaced: the API key, the
/// protected `link` value and the file name kept as written.
pub fn link_shape(link: &str, key: &str) -> String {
    let link = scrub_key(link, key);
    let Some((path, query)) = link.split_once('?') else { return link };
    let params: Vec<String> = query.split('&').map(|p| if p.starts_with("link=") { "link={TOKEN}".to_string() } else { p.to_string() }).collect();
    format!("{path}?{}", params.join("&"))
}

fn short(s: &str) -> String {
    s.chars().take(800).collect()
}

struct Run {
    key: String,
    steps: Vec<Value>,
}

impl Run {
    fn get(&self, path: &str) -> http::Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// A search and grabs of the releases at `grab`: the feed's items and links, and where each
    /// grabbed link leads.
    fn search(&mut self, label: &str, site: &str, id: u64, grab: &[usize]) {
        mock("DELETE", "/__mock/log", None);
        let path = format!("/{id}/api?t=search&q=x");
        let r = self.get(&path);
        std::thread::sleep(SETTLE);
        let items = feed_items(&r.body);
        let links = item_links(&r.body);
        let enclosures: Vec<Option<String>> = r.body.split("<item>").skip(1).map(|c| c.split("<enclosure url=\"").nth(1).and_then(|s| s.split('"').next()).map(|l| l.replace("&amp;", "&"))).collect();
        let mut answer = json!({"status": r.status, "headers": kept_headers(&r), "items": items.len(), "upstream": upstream(site)});
        if items.is_empty() {
            answer["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        answer["feed_items"] = json!(items);
        answer["links"] = json!(links.iter().map(|l| l.as_deref().map(|l| link_shape(l, &self.key))).collect::<Vec<_>>());
        answer["enclosures"] = json!(enclosures.iter().map(|l| l.as_deref().map(|l| link_shape(l, &self.key))).collect::<Vec<_>>());
        let mut grabs = Vec::new();
        for &n in grab {
            let link = links.get(n).cloned().flatten();
            grabs.push(json!({"item": n, "grab": link.as_deref().map(|l| self.grab(site, l))}));
        }
        answer["grabs"] = json!(grabs);
        println!("--- {label}: {} {} items", r.status, items.len());
        self.steps.push(json!({"step": label, "site": site, "path": path, "answer": answer}));
    }

    /// Where a download link leads: Prowlarr's answer and the site's requests meanwhile.
    fn grab(&self, site: &str, link: &str) -> Value {
        mock("DELETE", "/__mock/log", None);
        let (r, body) = http::request_bytes("GET", link, &[], None, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
        std::thread::sleep(SETTLE);
        let base = site_url(site);
        let location = r.header("location").map(|l| l.replace(&base, "{SITE}/"));
        let file = if body.starts_with(b"d8:announce") || body == crate::compare_options::TORRENT.as_bytes() {
            "torrent".to_string()
        } else if body == NZB.as_bytes() {
            "nzb".to_string()
        } else {
            short(&scrub_key(&String::from_utf8_lossy(&body), &self.key))
        };
        let out = json!({"status": r.status, "location": location, "content_type": r.header("content-type"), "body": file, "upstream": upstream(site)});
        println!("    grab: {} {}", r.status, location.as_deref().unwrap_or(""));
        out
    }

    /// The indexer saved with a change; Prowlarr's answer and the item it keeps.
    fn put(&mut self, label: &str, id: u64, change: impl FnOnce(&mut Value)) {
        let mut item = api(&self.key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
        change(&mut item);
        let r = api(&self.key, "PUT", &format!("/api/v1/indexer/{id}?forceSave=true"), Some(&item.to_string()));
        let kept = api(&self.key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
        std::thread::sleep(SETTLE);
        println!("--- {label}: {} redirect {}", r.status, kept["redirect"]);
        self.steps.push(json!({"step": label, "status": r.status, "body": if r.status / 100 == 2 { json!("") } else { json!(short(&r.body)) }, "redirect": kept["redirect"]}));
    }
}

/// Every kind in Prowlarr's schema, grouped by (implementation, redirect, supportsRedirect): how
/// many, and the first few names.
fn schema_defaults(schema: &[Value]) -> Vec<Value> {
    let mut groups: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    for i in schema {
        let k = (i["implementation"].as_str().unwrap_or("").to_string(), i["redirect"].to_string(), i["supportsRedirect"].to_string());
        groups.entry(k).or_default().push(i["definitionName"].as_str().or(i["name"].as_str()).unwrap_or("").to_string());
    }
    groups.into_iter().map(|((imp, red, sup), names)| json!({"implementation": imp, "redirect": red, "supportsRedirect": sup, "count": names.len(), "first": names.into_iter().take(3).collect::<Vec<_>>()})).collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/redirect"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (site, kind, _, _) in INDEXERS {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&site_config(site, kind).to_string()));
        assert_eq!(r.status, 200, "mock rejected {site}: {}", r.body);
    }
    let r = mock("PUT", &format!("/__mock/sites/{LIMIT_SITE}"), Some(&site_config(LIMIT_SITE, "torznab").to_string()));
    assert_eq!(r.status, 200, "mock rejected {LIMIT_SITE}: {}", r.body);

    let data = rig::run_dir().join("prowlarr-redirect");
    let _ = std::fs::remove_dir_all(&data);
    let targets: Vec<(&str, String)> = INDEXERS.iter().filter(|i| i.1 == "cardigann").map(|i| (i.2, site_url(i.0))).collect();
    let target_refs: Vec<(&str, &str)> = targets.iter().map(|(d, u)| (*d, u.as_str())).collect();
    install_defs(&data, &["dredgrbenchjson", "dredgrlogincookie"], &target_refs);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut run = Run { key: key.clone(), steps: Vec::new() };
    run.steps.push(json!({"step": "schema", "kinds": schema_defaults(&schema)}));

    let item_for = |site: &str, kind: &str, what: &str| -> Value {
        let url = site_url(site);
        match kind {
            "torznab" => crate::compare_newznab::generic_item(&schema, "Torznab", site, url.trim_end_matches('/'), None, None),
            "newznab" => crate::compare_newznab::generic_item(&schema, "Newznab", site, url.trim_end_matches('/'), Some(SITE_KEY), None),
            _ => {
                let mut item = schema.iter().find(|s| s["definitionName"] == what).unwrap_or_else(|| panic!("{what} is not in Prowlarr's schema")).clone();
                item["enable"] = json!(true);
                item["appProfileId"] = json!(1);
                item["priority"] = json!(25);
                item["name"] = json!(site);
                set_field(&mut item, "baseUrl", json!(url));
                if what == "dredgrlogincookie" {
                    set_field(&mut item, "cookie", json!(COOKIE));
                }
                item
            }
        }
    };

    for &(site, kind, what, grabs) in INDEXERS {
        let item = item_for(site, kind, what);
        let schema_redirect = item["redirect"].clone();
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site} failed: {} {:.600}", r.status, r.body);
        let added = r.json();
        let id = added["id"].as_u64().expect("id");
        std::thread::sleep(SETTLE);
        println!("--- add {site}: id {id}, redirect {} (schema {schema_redirect}), supportsRedirect {}", added["redirect"], added["supportsRedirect"]);
        run.steps.push(json!({"step": format!("add {site}"), "site": site, "kind": kind, "id": id, "schema_redirect": schema_redirect, "redirect": added["redirect"], "supportsRedirect": added["supportsRedirect"]}));
        let first = added["redirect"].as_bool().unwrap_or(false);
        run.search(&format!("{site}: search, redirect {}", if first { "on" } else { "off" }), site, id, grabs);
        run.put(&format!("{site}: redirect {}", if first { "off" } else { "on" }), id, |i| i["redirect"] = json!(!first));
        run.search(&format!("{site}: search, redirect {}", if first { "off" } else { "on" }), site, id, grabs);
        if !first {
            // Back to the schema's default, after redirect on.
            run.put(&format!("{site}: redirect off again"), id, |i| i["redirect"] = json!(false));
        }
        if kind == "torznab" {
            run.put(&format!("{site}: redirect and prefer magnet on"), id, |i| {
                i["redirect"] = json!(true);
                set_field(i, "torrentBaseSettings.preferMagnetUrl", json!(true));
            });
            run.search(&format!("{site}: search, redirect and prefer magnet on"), site, id, grabs);
        }
    }

    // Grabs that are only redirected, against a grab limit of 2 an hour.
    let mut item = item_for(LIMIT_SITE, "torznab", "Torznab");
    item["redirect"] = json!(true);
    set_field(&mut item, "baseSettings.grabLimit", json!(GRAB_LIMIT));
    set_field(&mut item, "baseSettings.limitsUnit", json!(1));
    let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding {LIMIT_SITE} failed: {} {:.600}", r.status, r.body);
    let id = r.json()["id"].as_u64().expect("id");
    std::thread::sleep(SETTLE);
    run.steps.push(json!({"step": "add limited", "site": LIMIT_SITE, "id": id, "redirect": r.json()["redirect"]}));
    run.search("limited: search, redirect on, grab limit 2 an hour", LIMIT_SITE, id, &[0, 2, 5]);

    let doc = json!({"prowlarr": version, "steps": run.steps});
    std::fs::write(dir.join("redirect.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// The kinds whose `redirect` Prowlarr 2.7.0 honours (`supportsRedirect` in its schema); every
/// other kind (every Cardigann definition, the other native trackers) keeps the option but grabs
/// through Prowlarr whatever it says.
#[cfg(test)]
pub(crate) const SUPPORTS_REDIRECT: &[&str] = &["FileList", "HDBits", "Nebulance", "Newznab", "Orpheus", "Redacted", "Torznab"];

/// The kinds whose `redirect` is on by default (and cannot be switched off: Usenet).
#[cfg(test)]
pub(crate) const REDIRECT_BY_DEFAULT: &[&str] = &["Newznab"];

/// Prowlarr's answer to switching a Usenet indexer's redirect off (400, `propertyName`
/// `Redirect`).
#[cfg(test)]
pub(crate) const USENET_NEEDS_REDIRECT: &str = "Redirect must be enabled for Usenet indexers";

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{GRAB_LIMIT, REDIRECT_BY_DEFAULT, SUPPORTS_REDIRECT, USENET_NEEDS_REDIRECT};
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/redirect/redirect.json"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare redirect`", path.display()))).expect("json")
    }

    /// What a grab does by Prowlarr's rule.
    #[derive(Debug, PartialEq)]
    enum Grab {
        /// 301 to the magnet link, the site not asked.
        Magnet,
        /// 301 to the site's link, the site not asked.
        Redirect,
        /// The site's file fetched (once, with the session where the site has one) and answered.
        Fetch,
        /// Refused at the grab limit.
        Limit,
    }

    /// The rule: a magnet is always redirected to; the site's link is redirected to when the kind
    /// supports redirect and it is on, else fetched; every grab counts against the grab limit,
    /// redirected ones too.
    fn rule(supports: bool, redirect: bool, magnet: bool, grabs_before: u64, limit: Option<u64>) -> Grab {
        if limit.is_some_and(|l| grabs_before >= l) {
            Grab::Limit
        } else if magnet {
            Grab::Magnet
        } else if supports && redirect {
            Grab::Redirect
        } else {
            Grab::Fetch
        }
    }

    fn observed(g: &Value) -> Grab {
        let status = g["status"].as_u64().expect("status");
        let location = g["location"].as_str().unwrap_or("");
        let upstream = g["upstream"].as_array().expect("upstream");
        match status {
            301 if location.starts_with("magnet:") && upstream.is_empty() => Grab::Magnet,
            301 if location.starts_with("{SITE}/") && upstream.is_empty() => Grab::Redirect,
            200 if upstream.len() == 1 && upstream[0]["status"] == 200 && matches!(g["body"].as_str(), Some("torrent" | "nzb")) => Grab::Fetch,
            429 if upstream.is_empty() => Grab::Limit,
            _ => panic!("a grab no rule explains: {g}"),
        }
    }

    #[test]
    fn prowlarrs_rule_predicts_every_grab() {
        let g = golden();
        let steps = g["steps"].as_array().expect("steps");
        // The schema: which kinds honour redirect, which have it on by default.
        let kinds = steps[0]["kinds"].as_array().expect("kinds");
        let supports: Vec<&str> = kinds.iter().filter(|k| k["supportsRedirect"] == "true").map(|k| k["implementation"].as_str().expect("implementation")).collect();
        assert_eq!(supports, SUPPORTS_REDIRECT);
        let on: Vec<&str> = kinds.iter().filter(|k| k["redirect"] == "true").map(|k| k["implementation"].as_str().expect("implementation")).collect();
        assert_eq!(on, REDIRECT_BY_DEFAULT);

        let (mut site_supports, mut redirect, mut usenet) = (false, false, false);
        let mut limit = None;
        // Per site and release: the file fetched (redirect off) and the link redirected to (on).
        let mut fetched: std::collections::BTreeMap<(String, u64), String> = Default::default();
        let mut redirected: std::collections::BTreeMap<(String, u64), String> = Default::default();
        let (mut grabs, mut checked) = (0, 0);
        for step in &steps[1..] {
            let label = step["step"].as_str().expect("step");
            if label.starts_with("add") {
                let kind = step["kind"].as_str().unwrap_or("torznab");
                site_supports = kind != "cardigann";
                usenet = kind == "newznab";
                redirect = step["redirect"].as_bool().expect("redirect");
                assert_eq!(redirect, usenet || label == "add limited", "{label}: the default");
                if label == "add limited" {
                    (limit, grabs) = (Some(GRAB_LIMIT), 0);
                }
                continue;
            }
            if step.get("answer").is_none() {
                // A change of the option.
                let wanted = label.contains("redirect on") || label.contains("redirect and prefer magnet on");
                if usenet && !wanted {
                    assert_eq!(step["status"], 400, "{label}");
                    assert!(step["body"].as_str().expect("body").contains(USENET_NEEDS_REDIRECT), "{label}");
                } else {
                    assert_eq!(step["status"], 202, "{label}");
                    redirect = wanted;
                }
                assert_eq!(step["redirect"], redirect, "{label}: kept");
                continue;
            }
            let site = step["site"].as_str().expect("site");
            let prefer_magnet = label.contains("prefer magnet");
            for grab in step["answer"]["grabs"].as_array().expect("grabs") {
                let n = grab["item"].as_u64().expect("item");
                let got = &grab["grab"];
                let location = got["location"].as_str().unwrap_or("");
                // Whether the release's link is a magnet: told by the page (in the feed's order,
                // `tz-magnets.xml`'s release 04 left out: the second is a magnet only; the
                // first and fifth have one besides the file, taken with prefer magnet), checked
                // by the answer.
                let magnet = location.starts_with("magnet:");
                if site == "rdtz" || site == "rdlim" {
                    let has_magnet = n == 1 || (prefer_magnet && [0, 4].contains(&n));
                    assert_eq!(magnet, has_magnet, "{label}: release {n}");
                }
                let want = rule(site_supports, redirect, magnet, grabs, limit);
                assert_eq!(observed(got), want, "{label}: release {n}");
                checked += 1;
                if want != Grab::Limit {
                    grabs += 1;
                }
                // The session goes with a fetch from a login site.
                if want == Grab::Fetch {
                    assert_eq!(got["upstream"][0]["cookie"], site == "rdlogin", "{label}: release {n}");
                    let uri = got["upstream"][0]["uri"].as_str().expect("uri");
                    fetched.insert((site.to_string(), n), uri.trim_start_matches(&format!("/site/{site}/")).to_string());
                }
                if want == Grab::Redirect {
                    redirected.insert((site.to_string(), n), location.trim_start_matches("{SITE}/").to_string());
                }
            }
        }
        assert_eq!(checked, 34, "grabs recorded");
        // A redirect sends the app where Prowlarr would have fetched from.
        let both: Vec<_> = redirected.iter().filter_map(|(k, v)| fetched.get(k).map(|f| (k, f, v))).collect();
        assert_eq!(both.len(), 4, "Torznab releases grabbed both ways");
        for (k, f, v) in both {
            assert_eq!(f, v, "{k:?}");
        }
    }
}
