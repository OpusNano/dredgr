//! `cargo xt compare redirect`: what the pinned Prowlarr does with an indexer's `redirect` option
//! the default and `supportsRedirect` of every kind in its schema, then for a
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
//! compare_redirect`. Loopback only, inside the rig namespace.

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

/// The site's address: a host of its own in [`rig::Range::Redirect`], so Prowlarr's per-host
/// spacing never makes one site's request wait for another's.
pub fn site_url(site: &str) -> String {
    let n = INDEXERS.iter().position(|i| i.0 == site).unwrap_or(INDEXERS.len()) + 1;
    rig::Range::Redirect.site_url(n, site)
}

/// The Newznab page with its links on `base`; the first release's link carries a query.
pub fn nz_page(base: &str) -> String {
    page("nz-items.xml")
        .replace("aaaa1.nzb&amp;i=1&amp;r=x", "aaaa1.nzb?i=1&amp;r=x")
        .replace("http://usenet.invalid/", base)
}

fn site_config(site: &str, kind: &str) -> Value {
    let base = site_url(site);
    match kind {
        "torznab" => crate::compare_limits::site_config(&base, false),
        "newznab" => {
            let mut routes = vec![
                json!({"path": "api", "query": format!("t=caps&apikey={SITE_KEY}"), "content_type": "application/xml", "body": page("nzcaps-main.xml")}),
            ];
            for n in 1..=12 {
                for ext in ["nzb", "torrent"] {
                    let (ct, body) = if ext == "nzb" {
                        ("application/x-nzb", NZB)
                    } else {
                        ("application/x-bittorrent", crate::compare_options::TORRENT)
                    };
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
            let cookie = e["headers"].as_array().is_some_and(|h| {
                h.iter().any(|kv| {
                    kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("cookie"))
                        && kv[1].as_str().is_some_and(|v| v.contains(COOKIE))
                })
            });
            json!({"method": e["method"], "uri": e["uri"], "status": e["status"], "cookie": cookie})
        })
        .collect()
}

/// A link Prowlarr handed out, its parts that change per run replaced: the API key, the
/// protected `link` value and the file name kept as written.
pub fn link_shape(link: &str, key: &str) -> String {
    let link = scrub_key(link, key);
    let Some((path, query)) = link.split_once('?') else { return link };
    let params: Vec<String> = query
        .split('&')
        .map(|p| if p.starts_with("link=") { "link={TOKEN}".to_string() } else { p.to_string() })
        .collect();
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
        http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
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
        let enclosures: Vec<Option<String>> = r
            .body
            .split("<item>")
            .skip(1)
            .map(|c| {
                c.split("<enclosure url=\"").nth(1).and_then(|s| s.split('"').next()).map(|l| l.replace("&amp;", "&"))
            })
            .collect();
        let mut answer =
            json!({"status": r.status, "headers": kept_headers(&r), "items": items.len(), "upstream": upstream(site)});
        if items.is_empty() {
            answer["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        answer["feed_items"] = json!(items);
        answer["links"] =
            json!(links.iter().map(|l| l.as_deref().map(|l| link_shape(l, &self.key))).collect::<Vec<_>>());
        answer["enclosures"] =
            json!(enclosures.iter().map(|l| l.as_deref().map(|l| link_shape(l, &self.key))).collect::<Vec<_>>());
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
        let k = (
            i["implementation"].as_str().unwrap_or("").to_string(),
            i["redirect"].to_string(),
            i["supportsRedirect"].to_string(),
        );
        groups
            .entry(k)
            .or_default()
            .push(i["definitionName"].as_str().or(i["name"].as_str()).unwrap_or("").to_string());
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
    let targets: Vec<(&str, String)> =
        INDEXERS.iter().filter(|i| i.1 == "cardigann").map(|i| (i.2, site_url(i.0))).collect();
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
            "torznab" => {
                crate::compare_newznab::generic_item(&schema, "Torznab", site, url.trim_end_matches('/'), None, None)
            }
            "newznab" => crate::compare_newznab::generic_item(
                &schema,
                "Newznab",
                site,
                url.trim_end_matches('/'),
                Some(SITE_KEY),
                None,
            ),
            _ => {
                let mut item = schema
                    .iter()
                    .find(|s| s["definitionName"] == what)
                    .unwrap_or_else(|| panic!("{what} is not in Prowlarr's schema"))
                    .clone();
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
        println!(
            "--- add {site}: id {id}, redirect {} (schema {schema_redirect}), supportsRedirect {}",
            added["redirect"], added["supportsRedirect"]
        );
        run.steps.push(json!({"step": format!("add {site}"), "site": site, "kind": kind, "id": id, "schema_redirect": schema_redirect, "redirect": added["redirect"], "supportsRedirect": added["supportsRedirect"]}));
        let first = added["redirect"].as_bool().unwrap_or(false);
        run.search(&format!("{site}: search, redirect {}", if first { "on" } else { "off" }), site, id, grabs);
        run.put(&format!("{site}: redirect {}", if first { "off" } else { "on" }), id, |i| {
            i["redirect"] = json!(!first)
        });
        run.search(&format!("{site}: search, redirect {}", if first { "off" } else { "on" }), site, id, grabs);
        if !first {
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
    std::fs::write(dir.join("redirect.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// The kinds whose `redirect` Prowlarr 2.7.0 honours (`supportsRedirect` in its schema); every
/// other kind (every Cardigann definition, the other native trackers) keeps the option but grabs
/// through Prowlarr whatever it says.
#[cfg(test)]
pub(crate) const SUPPORTS_REDIRECT: &[&str] =
    &["FileList", "HDBits", "Nebulance", "Newznab", "Orpheus", "Redacted", "Torznab"];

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
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare redirect`", path.display())),
        )
        .expect("json")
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
            200 if upstream.len() == 1
                && upstream[0]["status"] == 200
                && matches!(g["body"].as_str(), Some("torrent" | "nzb")) =>
            {
                Grab::Fetch
            }
            429 if upstream.is_empty() => Grab::Limit,
            _ => panic!("a grab no rule explains: {g}"),
        }
    }

    #[test]
    fn prowlarrs_rule_predicts_every_grab() {
        let g = golden();
        let steps = g["steps"].as_array().expect("steps");
        let kinds = steps[0]["kinds"].as_array().expect("kinds");
        let supports: Vec<&str> = kinds
            .iter()
            .filter(|k| k["supportsRedirect"] == "true")
            .map(|k| k["implementation"].as_str().expect("implementation"))
            .collect();
        assert_eq!(supports, SUPPORTS_REDIRECT);
        let on: Vec<&str> = kinds
            .iter()
            .filter(|k| k["redirect"] == "true")
            .map(|k| k["implementation"].as_str().expect("implementation"))
            .collect();
        assert_eq!(on, REDIRECT_BY_DEFAULT);

        let (mut site_supports, mut redirect, mut usenet) = (false, false, false);
        let mut limit = None;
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
            let option_change = step.get("answer").is_none();
            if option_change {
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
                let magnet = location.starts_with("magnet:");
                if site == "rdtz" || site == "rdlim" {
                    let magnet_only = n == 1;
                    let magnet_beside_file = [0, 4].contains(&n);
                    let has_magnet = magnet_only || (prefer_magnet && magnet_beside_file);
                    assert_eq!(magnet, has_magnet, "{label}: release {n}");
                }
                let want = rule(site_supports, redirect, magnet, grabs, limit);
                assert_eq!(observed(got), want, "{label}: release {n}");
                checked += 1;
                if want != Grab::Limit {
                    grabs += 1;
                }
                if want == Grab::Fetch {
                    assert_eq!(
                        got["upstream"][0]["cookie"],
                        site == "rdlogin",
                        "{label}: release {n}: the session goes only with a login site's fetch"
                    );
                    let uri = got["upstream"][0]["uri"].as_str().expect("uri");
                    fetched
                        .insert((site.to_string(), n), uri.trim_start_matches(&format!("/site/{site}/")).to_string());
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
            assert_eq!(f, v, "{k:?}: a redirect leads where Prowlarr fetched from");
        }
    }
}

/// Replays `verify/golden/<prowlarr>/redirect/redirect.json` through dredgr's server, in process
/// the same indexers on a local site serving the same pages (the Cardigann sites
/// a JSON page of the recorded titles; the login site its files only with the session cookie),
/// the option set and changed as Prowlarr's was; every search's site requests and items, every
/// grab's status, `Location`, file and site requests (with the cookie or without), the Usenet
/// refusal and the grab limit, against Prowlarr's.
#[cfg(test)]
mod replay {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    use dredgr_server::api::{Snapshot, State};
    use dredgr_server::config::{IndexerConfig, IndexerOptions, LimitsUnit, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use serde_json::Value;

    use super::{COOKIE, GRAB_LIMIT, NZB, USENET_NEEDS_REDIRECT, nz_page};
    use crate::compare::feed_items;
    use crate::compare_newznab::page;
    use crate::compare_options::replay::{ask, limits};
    use crate::compare_options::{CAPS, TORRENT, item_links, site_page};
    use crate::compare_sync::SITE_KEY;
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/redirect/redirect.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare redirect`", path.display())),
        )
        .expect("json")
    }

    /// The sites: what each asked for (URI, with the session cookie), and the Cardigann sites'
    /// titles (from the recording's feed).
    #[derive(Default)]
    struct Sites {
        asked: Mutex<Vec<(String, String, bool)>>,
        titles: Mutex<BTreeMap<String, Vec<String>>>,
    }

    impl Sites {
        /// The site's requests since the last look, without caps (fetched when needed by both,
        /// not at the same moments).
        fn asked(&self, site: &str) -> Vec<(String, bool)> {
            let mut all = self.asked.lock().unwrap();
            let mine =
                all.iter().filter(|a| a.0 == site && !a.1.contains("t=caps")).map(|a| (a.1.clone(), a.2)).collect();
            all.retain(|a| a.0 != site);
            mine
        }

        fn answer(
            &self,
            base: &str,
            site: &str,
            target: &str,
            cookie: bool,
        ) -> (u16, Vec<(&'static str, String)>, Vec<u8>) {
            let rest = target.strip_prefix(&format!("/site/{site}/")).unwrap_or("");
            let base = format!("{base}/site/{site}/");
            let ok = |ct: &'static str, body: Vec<u8>| (200, vec![("content-type", ct.to_string())], body);
            match site {
                "rdtz" | "rdlim" if rest.starts_with("api?t=caps") => ok("application/xml", page(CAPS).into_bytes()),
                "rdtz" | "rdlim" if rest.starts_with("dl/") => {
                    ok("application/x-bittorrent", TORRENT.as_bytes().to_vec())
                }
                "rdtz" | "rdlim" => ok("application/rss+xml", site_page(&base).into_bytes()),
                "rdnz" if rest.starts_with("api?t=caps") => ok("application/xml", page("nzcaps-main.xml").into_bytes()),
                "rdnz" if rest.starts_with("getnzb/") && rest.contains(".nzb") => {
                    ok("application/x-nzb", NZB.as_bytes().to_vec())
                }
                "rdnz" => ok("application/rss+xml", nz_page(&base).into_bytes()),
                _ if site == "rdlogin" && !cookie => {
                    (302, vec![("location", "login.php?returnto=%2Findex.php".to_string())], Vec::new())
                }
                _ if rest == "index.php" => ok("text/html", b"<a href=\"logout.php\">Logout</a>".to_vec()),
                _ if rest.starts_with("download/") => ok("application/x-bittorrent", TORRENT.as_bytes().to_vec()),
                _ if rest.starts_with("api/torrents") => {
                    let titles = self.titles.lock().unwrap().get(site).cloned().unwrap_or_default();
                    let rows: Vec<String> = titles.iter().enumerate().map(|(i, t)| format!("{{\"id\":{},\"name\":\"{t}\",\"size\":1500000000,\"seeders\":11,\"leechers\":3,\"completed\":7,\"created_unix\":1762464000,\"category_id\":2,\"info_hash\":\"{:040x}\",\"freeleech\":0}}", i + 1, i + 1)).collect();
                    ok(
                        "application/json",
                        format!("{{\"data\":[{}],\"total\":{}}}", rows.join(","), rows.len()).into_bytes(),
                    )
                }
                _ => (404, Vec::new(), Vec::new()),
            }
        }
    }

    async fn serve(sites: Arc<Sites>) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let served = base.clone();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let (sites, base) = (Arc::clone(&sites), served.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            buf.drain(..end + 4);
                            let target = head.split(' ').nth(1).unwrap_or("").to_string();
                            let cookie = head
                                .lines()
                                .any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains(COOKIE));
                            let site = target
                                .strip_prefix("/site/")
                                .and_then(|r| r.split('/').next())
                                .unwrap_or("")
                                .to_string();
                            let answer = sites.answer(&base, &site, &target, cookie);
                            sites.asked.lock().unwrap().push((site, target, cookie));
                            let mut out = format!("HTTP/1.1 {} X\r\ncontent-length: {}\r\n", answer.0, answer.2.len());
                            for (k, v) in &answer.1 {
                                out.push_str(&format!("{k}: {v}\r\n"));
                            }
                            out.push_str("\r\n");
                            let mut bytes = out.into_bytes();
                            bytes.extend_from_slice(&answer.2);
                            if s.write_all(&bytes).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        base
    }

    /// The indexer a recorded `add` step made, on the local site.
    fn indexer(id: u32, site: &str, kind: &str, base: &str) -> IndexerConfig {
        let url = format!("{base}/site/{site}/");
        let generic = |key: Option<&str>| TorznabConfig {
            api_path: "/api".into(),
            api_key: key.map(str::to_string),
            additional_parameters: None,
        };
        let defs = rig::root().join("rig/defs");
        let mut cfg = IndexerConfig {
            id,
            name: site.into(),
            definition: None,
            torznab: None,
            native: None,
            newznab: None,
            base_url: url,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: IndexerOptions::default(),
            source: Default::default(),
        };
        match (site, kind) {
            (_, "newznab") => cfg.newznab = Some(generic(Some(SITE_KEY))),
            ("rdpub", _) => cfg.definition = Some(defs.join("dredgrbenchjson.yml")),
            ("rdlogin", _) => {
                cfg.definition = Some(defs.join("dredgrlogincookie.yml"));
                cfg.settings = vec![("cookie".into(), COOKIE.into())];
            }
            _ => cfg.torznab = Some(generic(None)),
        }
        cfg
    }

    /// What dredgr does on purpose otherwise than Prowlarr here, each in `verify/EXPLAINED.toml`:
    /// a Newznab item whose attributes are Torznab's is read.
    const DIFFERENT: &[&str] = &[
        "rdnz: search, redirect off: only dredgr: 10 Torznab attributes in a Newznab feed",
        "rdnz: search, redirect on: only dredgr: 10 Torznab attributes in a Newznab feed",
    ];

    #[tokio::test]
    async fn redirect_as_prowlarr() {
        let g = golden();
        let sites = Arc::new(Sites::default());
        let base = serve(Arc::clone(&sites)).await;
        let s = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: Default::default(),
        });
        let mut cfgs: BTreeMap<u32, IndexerConfig> = BTreeMap::new();
        let put = |cfgs: &BTreeMap<u32, IndexerConfig>| {
            let indexers = cfgs
                .iter()
                .map(|(&id, cfg)| {
                    let ix = Indexer::with_limits(cfg.clone(), limits());
                    let ix = match s.indexer(id) {
                        Some(old) => ix.continuing(&old),
                        None => ix,
                    };
                    (id, Arc::new(ix))
                })
                .collect();
            s.config.replace(Snapshot { indexers });
        };
        let (mut found, mut grabs, mut changes) = (BTreeSet::new(), 0, 0);
        let mut current: Option<u32> = None;
        let mut built_since_last_search = true;
        for step in &g["steps"].as_array().expect("steps")[1..] {
            let label = step["step"].as_str().expect("step");
            if label.starts_with("add") {
                let id = step["id"].as_u64().expect("id") as u32;
                let site = step["site"].as_str().expect("site");
                let mut cfg = indexer(id, site, step["kind"].as_str().unwrap_or("torznab"), &base);
                if label == "add limited" {
                    (cfg.options.redirect, cfg.options.grab_limit, cfg.options.limits_unit) =
                        (Some(true), Some(GRAB_LIMIT as u32), LimitsUnit::Hour);
                }
                cfgs.insert(id, cfg);
                put(&cfgs);
                built_since_last_search = true;
                let ix = s.indexer(id).expect("indexer");
                assert_eq!(
                    ix.cfg.options.redirect_on(ix.is_usenet()),
                    step["redirect"].as_bool().expect("redirect"),
                    "{label}: the default"
                );
                if let Some(supports) = step["supportsRedirect"].as_bool() {
                    assert_eq!(ix.supports_redirect(), supports, "{label}: supportsRedirect");
                }
                current = Some(id);
                continue;
            }
            let id = current.expect("an indexer");
            if step.get("answer").is_none() {
                // A change of the option, refused for Usenet off as Prowlarr refuses it.
                let mut cfg = cfgs[&id].clone();
                cfg.options.redirect =
                    Some(label.ends_with("redirect on") || label.ends_with("redirect and prefer magnet on"));
                cfg.options.prefer_magnet_url |= label.contains("prefer magnet on");
                match cfg.options.problem(cfg.newznab.is_some()) {
                    Some(p) => {
                        assert_eq!(step["status"], 400, "{label}: refused, Prowlarr did not");
                        assert_eq!(p.api, "redirect", "{label}");
                        assert!(
                            p.why.to_lowercase().contains(&USENET_NEEDS_REDIRECT.to_lowercase()),
                            "{label}: {}",
                            p.why
                        );
                    }
                    None => {
                        assert_eq!(step["status"], 202, "{label}: accepted, Prowlarr refused");
                        cfgs.insert(id, cfg);
                        put(&cfgs);
                        built_since_last_search = true;
                    }
                }
                let ix = s.indexer(id).expect("indexer");
                assert_eq!(
                    ix.cfg.options.redirect_on(ix.is_usenet()),
                    step["redirect"].as_bool().expect("redirect"),
                    "{label}: kept"
                );
                changes += 1;
                continue;
            }
            let site = step["site"].as_str().expect("site");
            let answer = &step["answer"];
            let their_items = answer["feed_items"].as_array().expect("feed_items");
            sites.titles.lock().unwrap().insert(
                site.to_string(),
                their_items.iter().map(|i| i["title"].as_str().expect("title").to_string()).collect(),
            );
            sites.asked(site);
            // The recording waited `SETTLE` between steps: an equal search on an indexer that did
            // not change since is past the time it would share the one before.
            if !built_since_last_search {
                tokio::time::sleep(dredgr_server::transport::HOST_SPACING + std::time::Duration::from_millis(100))
                    .await;
            }
            built_since_last_search = false;
            let path = step["path"].as_str().expect("path");
            let got = ask(&s, &format!("{path}&apikey=k")).await;
            assert_eq!(got.status as u64, answer["status"].as_u64().expect("status"), "{label}: {}", got.body);
            let ours_asked: Vec<String> = sites.asked(site).into_iter().map(|a| a.0).collect();
            let their_asked: Vec<String> = answer["upstream"]
                .as_array()
                .expect("upstream")
                .iter()
                .filter_map(|u| u["uri"].as_str())
                .filter(|u| !u.contains("t=caps"))
                .map(str::to_string)
                .collect();
            if ours_asked != their_asked {
                found.insert(format!("{label}: requests: prowlarr {their_asked:?} | dredgr {ours_asked:?}"));
            }
            let ours: Vec<String> = feed_items(&got.body).iter().map(|i| i["title"].to_string()).collect();
            let theirs_titles: Vec<String> =
                their_items.iter().map(|i| i["title"].as_str().expect("title").to_string()).collect();
            for t in ours.iter().filter(|t| !theirs_titles.contains(t)) {
                found.insert(format!("{label}: only dredgr: {t}"));
            }
            for t in theirs_titles.iter().filter(|t| !ours.contains(t)) {
                found.insert(format!("{label}: only prowlarr: {t}"));
            }
            let links = item_links(&got.body);
            let site_base = format!("{base}/site/{site}/");
            for grab in answer["grabs"].as_array().expect("grabs") {
                let n = grab["item"].as_u64().expect("item") as usize;
                let theirs = &grab["grab"];
                let at = ours
                    .iter()
                    .position(|t| *t == theirs_titles[n])
                    .unwrap_or_else(|| panic!("{label}: release {n} missing"));
                let link = links[at].as_deref().expect("a link");
                let got = ask(&s, link.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                let what = format!("{label}: release {n}");
                assert_eq!(got.status as u64, theirs["status"].as_u64().expect("status"), "{what}: {}", got.body);
                assert_eq!(
                    got.location.as_deref().map(|l| l.replace(&site_base, "{SITE}/")).as_deref(),
                    theirs["location"].as_str(),
                    "{what}: Location"
                );
                let their_fetch: Vec<(String, bool)> = theirs["upstream"]
                    .as_array()
                    .expect("upstream")
                    .iter()
                    .map(|u| (u["uri"].as_str().expect("uri").to_string(), u["cookie"].as_bool().expect("cookie")))
                    .collect();
                assert_eq!(sites.asked(site), their_fetch, "{what}: the site's requests");
                match got.status {
                    200 => {
                        assert_eq!(theirs["body"], "torrent", "{what}");
                        assert_eq!(got.body, TORRENT, "{what}");
                        assert_eq!(got.content_type.as_deref(), theirs["content_type"].as_str(), "{what}");
                    }
                    301 => assert_eq!((got.content_type.as_deref(), got.body.as_str()), (None, ""), "{what}: no body"),
                    429 => {
                        assert_eq!(got.body, theirs["body"].as_str().expect("body"), "{what}");
                        assert_eq!(got.content_type.as_deref(), Some("application/rss+xml"), "{what}");
                    }
                    other => panic!("{what}: {other}"),
                }
                grabs += 1;
            }
        }
        assert_eq!((grabs, changes), (34, 8), "recorded grabs and option changes");
        let expected: BTreeSet<String> = DIFFERENT.iter().map(|d| d.to_string()).collect();
        assert_eq!(found, expected, "differences other than the declared ones");
    }
}
