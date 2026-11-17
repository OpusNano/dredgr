//! `cargo xt compare backup`: a Prowlarr backup to read, for the importer (IM-a, D-188). The
//! pinned Prowlarr in the rig gets everything a user's Prowlarr holds: tags, sync profiles,
//! indexer proxies of each kind, a download client (a blackhole folder) and a notification, indexers of every kind
//! (Cardigann public, form login, cookie and API key definitions rewritten to the mock; Generic
//! Torznab and Newznab; two native trackers) with their options (disabled, priority, sync
//! profile, tags, seeds, prefer magnet, limits, download client, redirect), real Sonarr 4 (full
//! sync) and Radarr 6 (add and remove only) synced and Lidarr (sync off, never reached), the
//! host settings (authentication, global proxy, certificate validation, URL base, instance name),
//! a search that works and one that fails. Then its own backup command, the zip downloaded
//! through its API.
//!
//! Written to `verify/golden/<prowlarr>/import/`: `backup.zip` as Prowlarr made it and
//! `api.json`, Prowlarr's API view of the same things, which the importer's tests check the
//! reading against. Every credential is a throwaway value made up here (no account anywhere);
//! the API key is fixed in `config.xml` before the first start, so it is not random hex either.
//! Loopback only, inside the rig namespace: the native trackers' real hosts do not resolve there.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::api;
use crate::compare_sync::{self as recorded, PROWLARR_URL, SITE_KEY};
use crate::rig;

/// Prowlarr's API key in this recording: made up, not hex (so no secret check mistakes it).
pub(crate) const KEY: &str = "importrigkey-not-a-secret-000001";

/// The Generic Torznab site's key (made up).
const TORZNAB_KEY: &str = "torznabkey1";

/// Upstream definitions installed with their links rewritten to the mock: (definition, kind).
const DEFINITIONS: [(&str, &str); 4] = [("1337x", "public"), ("torrentleech", "form login"), ("13city", "cookie"), ("0dayfiles-api", "API key")];

fn mock_url(n: usize, name: &str) -> String {
    // Own loopback addresses: no other xtask uses 127.0.16.x.
    format!("http://127.0.16.{}:{}/site/{name}/", n + 1, rig::MOCK_PORT)
}

/// Set an item's field; a select field given a string takes the option of that name.
fn set(item: &mut Value, name: &str, value: Value) {
    let fields = item["fields"].as_array_mut().expect("fields");
    let names: Vec<String> = fields.iter().filter_map(|f| f["name"].as_str().map(str::to_string)).collect();
    let field = fields.iter_mut().find(|f| f["name"] == name).unwrap_or_else(|| panic!("no field {name} among {names:?}"));
    let value = match (field["selectOptions"].as_array(), &value) {
        (Some(options), Value::String(s)) => options.iter().find(|o| o["name"] == s.as_str()).map(|o| o["value"].clone()).unwrap_or_else(|| panic!("{name}: no option {s} in {options:?}")),
        _ => value,
    };
    field["value"] = value;
}

fn schema_item(schema: &Value, pick: impl Fn(&Value) -> bool, what: &str) -> Value {
    schema.as_array().and_then(|s| s.iter().find(|i| pick(i))).unwrap_or_else(|| panic!("{what} is not in Prowlarr's schema")).clone()
}

/// POST an item; its id. `force`: no test first (a proxy, client or site that is not there).
fn add(path: &str, item: &Value, force: bool) -> u64 {
    let q = if force { "?forceSave=true" } else { "" };
    let r = api(&rig::prowlarr_url(""), KEY, "POST", &format!("{path}{q}"), Some(&item.to_string()));
    assert_eq!(r.status, 201, "POST {path} {}: {} {:.600}", item["name"], r.status, r.body);
    r.json()["id"].as_u64().expect("id")
}

fn get(path: &str) -> Value {
    let r = api(&rig::prowlarr_url(""), KEY, "GET", path, None);
    assert_eq!(r.status, 200, "GET {path}: {} {:.300}", r.status, r.body);
    r.json()
}

/// Wait until Prowlarr has run no command for 3 s.
fn idle() {
    let started = Instant::now();
    let mut quiet = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let busy = get("/api/v1/command").as_array().is_some_and(|a| a.iter().any(|c| matches!(c["status"].as_str(), Some("queued" | "started"))));
        if busy {
            quiet = Instant::now();
        } else if quiet.elapsed() >= Duration::from_secs(3) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(180), "Prowlarr stayed busy for 3 min");
    }
}

/// A proxy of every kind on `port` (HTTP CONNECT, SOCKS4, SOCKS5 with or without a password; the
/// first byte tells which), each connection tunnelled to the mock's HTTPS port whatever it asks
/// for. Only for Prowlarr's proxy test while recording.
fn fake_proxy(port: u16) {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| panic!("listen on {port}: {e}"));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut c = conn;
                let mut byte = [0u8; 1];
                let take = |c: &mut std::net::TcpStream, n: usize| -> std::io::Result<Vec<u8>> {
                    let mut b = vec![0u8; n];
                    c.read_exact(&mut b)?;
                    Ok(b)
                };
                c.read_exact(&mut byte)?;
                match byte[0] {
                    5 => {
                        let n = take(&mut c, 1)?[0] as usize;
                        let methods = take(&mut c, n)?;
                        if methods.contains(&2) {
                            c.write_all(&[5, 2])?;
                            let head = take(&mut c, 2)?;
                            take(&mut c, head[1] as usize)?;
                            let plen = take(&mut c, 1)?[0] as usize;
                            take(&mut c, plen)?;
                            c.write_all(&[1, 0])?;
                        } else {
                            c.write_all(&[5, 0])?;
                        }
                        let head = take(&mut c, 4)?;
                        let addr = match head[3] {
                            1 => 4,
                            4 => 16,
                            _ => take(&mut c, 1)?[0] as usize,
                        };
                        take(&mut c, addr + 2)?;
                        c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
                    }
                    4 => {
                        let head = take(&mut c, 7)?;
                        let mut nul = 0;
                        let names = if head[3..6] == [0, 0, 0] && head[6] != 0 { 2 } else { 1 };
                        while nul < names {
                            c.read_exact(&mut byte)?;
                            nul += usize::from(byte[0] == 0);
                        }
                        c.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0])?;
                    }
                    _ => {
                        let mut head = vec![byte[0]];
                        while !head.ends_with(b"\r\n\r\n") {
                            c.read_exact(&mut byte)?;
                            head.push(byte[0]);
                        }
                        c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
                    }
                }
                let up = std::net::TcpStream::connect(("127.0.0.1", rig::MOCK_TLS_PORT))?;
                let (mut a, mut b) = (c.try_clone()?, up.try_clone()?);
                std::thread::spawn(move || std::io::copy(&mut a, &mut b));
                let (mut up, mut c) = (up, c);
                std::io::copy(&mut up, &mut c)?;
                Ok(())
            });
        }
    });
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let out = rig::root().join(format!("verify/golden/prowlarr-{version}/import"));
    std::fs::create_dir_all(&out).expect("golden dir");
    let generic = recorded::generic_sites();
    // synctv answers; syncmovies is left unset on the mock, so its search fails.
    let (tv, nzb, failing, all, grab) = (0, 3, 1, 4, 5);
    let mut tv_site = recorded::mock_site(&generic[tv]);
    tv_site["routes"][0]["query"] = json!(format!("t=caps&apikey={TORZNAB_KEY}"));
    crate::baseline::set_site(generic[tv].name, tv_site);
    crate::baseline::set_site(generic[nzb].name, recorded::mock_site(&generic[nzb]));
    crate::baseline::set_site(generic[all].name, recorded::mock_site(&generic[all]));
    // A site with torrent files to grab (`compare limits`' site; its releases are TV).
    crate::baseline::set_site(generic[grab].name, crate::compare_limits::site_config(&recorded::site_url(grab, generic[grab].name), false));

    let dir = rig::run_dir().join("compare-backup");
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("prowlarr");
    let custom = data.join("Definitions/Custom");
    std::fs::create_dir_all(&custom).expect("custom definitions dir");
    let sources = crate::corpus::sources();
    for (n, (id, _)) in DEFINITIONS.iter().enumerate() {
        let src = sources.iter().find(|s| s.id == *id).unwrap_or_else(|| panic!("{id} is not among the upstream definitions"));
        let text = crate::corpus::rewrite_links(&src.text, &mock_url(n, id)).unwrap_or_else(|| panic!("{id}: no links"));
        std::fs::write(custom.join(format!("{id}.yml")), text).expect("write definition");
    }
    std::fs::write(data.join("config.xml"), format!("<Config>\n  <ApiKey>{KEY}</ApiKey>\n</Config>\n")).expect("config.xml");
    let prowlarr = rig::start_prowlarr_at(&data);
    assert_eq!(prowlarr.key, KEY, "Prowlarr replaced the API key written before its first start");
    eprintln!("Prowlarr {} is up", prowlarr.version);
    // The apps' keys are fixed the same way: Prowlarr keeps them in the backup.
    let apps = ["sonarr", "radarr"].map(|app| {
        let at = dir.join(app);
        std::fs::create_dir_all(&at).expect("app dir");
        std::fs::write(at.join("config.xml"), format!("<Config>\n  <ApiKey>importrig{app}key-not-a-secret</ApiKey>\n</Config>\n")).expect("app config.xml");
        let a = rig::start_arr(app, &at, false);
        assert!(a.key.starts_with("importrig"), "{app} replaced the API key written before its first start");
        a
    });

    // Tags and sync profiles.
    let tag = |label: &str| add("/api/v1/tag", &json!({"label": label}), false);
    let (t_movies, t_tv, t_proxied, t_flare, t_anime, t_public) = (tag("movies"), tag("tv"), tag("proxied"), tag("flare"), tag("anime"), tag("public"));
    let interactive = add("/api/v1/appprofile", &json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}), false);
    let rss_only = add("/api/v1/appprofile", &json!({"name": "RSS only", "enableRss": true, "enableAutomaticSearch": false, "enableInteractiveSearch": false, "minimumSeeders": 1}), false);

    // Indexer proxies, a download client, a notification: none of them is there (forceSave).
    // Prowlarr tests a proxy even so, through a tunnel to a site of its own: each proxy port gets
    // a fake proxy that tunnels to the mock's HTTPS port, and certificates are not checked while
    // the proxies are added (the setting is put back below).
    for port in [18181, 18182, 18183] {
        fake_proxy(port);
    }
    crate::baseline::set_site("proxytest", json!({"kind": "xml", "total": 0, "host": "prowlarr.servarr.com", "fallback": {"status": 200, "content_type": "application/json", "body": "{}"}}));
    let mut host = get("/api/v1/config/host");
    host["certificateValidation"] = json!("disabled");
    let r = api(&rig::prowlarr_url(""), KEY, "PUT", &format!("/api/v1/config/host/{}", host["id"]), Some(&host.to_string()));
    assert_eq!(r.status / 100, 2, "host config: {} {:.500}", r.status, r.body);
    let proxy_schema = get("/api/v1/indexerproxy/schema");
    for (implementation, port, tags) in [("Http", 18181, vec![t_proxied]), ("Socks5", 18182, vec![t_proxied, t_anime]), ("Socks4", 18183, vec![])] {
        let mut item = schema_item(&proxy_schema, |i| i["implementation"] == implementation, implementation);
        item["name"] = json!(format!("{implementation} proxy"));
        item["tags"] = json!(tags);
        set(&mut item, "host", json!("127.0.0.1"));
        set(&mut item, "port", json!(port));
        if implementation != "Socks4" {
            set(&mut item, "username", json!("proxyuser"));
            set(&mut item, "password", json!("proxypass1"));
        }
        add("/api/v1/indexerproxy", &item, true);
    }
    let mut flare = schema_item(&proxy_schema, |i| i["implementation"] == "FlareSolverr", "FlareSolverr");
    flare["name"] = json!("FlareSolverr");
    flare["tags"] = json!([t_flare]);
    // FlareSolverr's answer to Prowlarr's test, as its public API documents it.
    let solved = json!({"status": "ok", "message": "", "solution": {"url": "https://prowlarr.servarr.com/v1/ping", "status": 200, "headers": {}, "response": "{}", "cookies": [], "userAgent": "Mozilla/5.0"}, "startTimestamp": 0, "endTimestamp": 1, "version": "3.3.21"});
    crate::baseline::set_site("flaresolverr", json!({"kind": "xml", "total": 0, "fallback": {"status": 200, "content_type": "application/json", "body": solved.to_string()}}));
    set(&mut flare, "host", json!(format!("http://127.0.0.1:{}/site/flaresolverr/", rig::MOCK_PORT)));
    set(&mut flare, "requestTimeout", json!(45));
    add("/api/v1/indexerproxy", &flare, true);
    // Outside the user's home: Prowlarr keeps the path in the backup.
    let folder = std::env::temp_dir().join("dredgr-backup-blackhole");
    std::fs::create_dir_all(&folder).expect("blackhole folder");
    let mut client = schema_item(&get("/api/v1/downloadclient/schema"), |i| i["implementation"] == "TorrentBlackhole", "TorrentBlackhole");
    client["name"] = json!("Blackhole");
    client["enable"] = json!(true);
    set(&mut client, "torrentFolder", json!(folder));
    let client = add("/api/v1/downloadclient", &client, true);
    let mut notification = schema_item(&get("/api/v1/notification/schema"), |i| i["implementation"] == "Webhook", "Webhook");
    notification["name"] = json!("Webhook");
    notification["onGrab"] = json!(true);
    crate::baseline::set_site("webhook", json!({"kind": "xml", "total": 0, "fallback": {"status": 200, "content_type": "text/plain", "body": ""}}));
    set(&mut notification, "url", json!(format!("http://127.0.0.1:{}/site/webhook/", rig::MOCK_PORT)));
    add("/api/v1/notification", &notification, true);

    // Indexers, in Prowlarr's id order.
    let schema = get("/api/v1/indexer/schema");
    let mut ids = Vec::new();
    let mut enabled = Vec::new();
    // Added switched off (Prowlarr tests an enabled indexer on add, `forceSave` or not, and these
    // sites are not all there), then switched on in bulk, which tests nothing.
    let mut indexer = |mut item: Value, name: &str, on: bool| {
        item["name"] = json!(name);
        item["enable"] = json!(false);
        if item["appProfileId"].as_u64().unwrap_or(0) == 0 {
            item["appProfileId"] = json!(1);
        }
        let id = add("/api/v1/indexer", &item, true);
        if on {
            enabled.push(id);
        }
        ids.push((id, name.to_string()));
    };
    let cardigann = |n: usize| {
        let id = DEFINITIONS[n].0;
        let mut item = schema_item(&schema, |i| i["definitionName"] == id, id);
        set(&mut item, "baseUrl", json!(mock_url(n, id)));
        item["priority"] = json!(25);
        item
    };
    // 1: public, selects and checkboxes, prefer magnet, tags.
    let mut item = cardigann(0);
    set(&mut item, "sort", json!("size"));
    set(&mut item, "disablesort", json!(true));
    set(&mut item, "torrentBaseSettings.preferMagnetUrl", json!(true));
    item["tags"] = json!([t_public]);
    indexer(item, "1337x", true);
    // 2: form login, disabled, priority, limits by the hour.
    let mut item = cardigann(1);
    set(&mut item, "username", json!("riguser"));
    set(&mut item, "password", json!("rigpassword1"));
    set(&mut item, "freeleech", json!(true));
    set(&mut item, "baseSettings.queryLimit", json!(100));
    set(&mut item, "baseSettings.grabLimit", json!(20));
    set(&mut item, "baseSettings.limitsUnit", json!("Hour"));
    item["priority"] = json!(5);
    indexer(item, "TorrentLeech", false);
    // 3: cookie login, through the HTTP and SOCKS5 proxies (tag), seeds.
    let mut item = cardigann(2);
    set(&mut item, "cookie", json!("uid=1; pass=rigcookie1"));
    set(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(3));
    set(&mut item, "torrentBaseSettings.seedRatio", json!(1.5));
    set(&mut item, "torrentBaseSettings.seedTime", json!(90));
    set(&mut item, "torrentBaseSettings.packSeedTime", json!(180));
    item["tags"] = json!([t_proxied]);
    indexer(item, "13City", true);
    // 4: API key, a sync profile of its own, a download client, grab redirect.
    let mut item = cardigann(3);
    set(&mut item, "apikey", json!("rigapikey1"));
    item["appProfileId"] = json!(interactive);
    item["downloadClientId"] = json!(client);
    item["redirect"] = json!(true);
    indexer(item, "0DayFiles", true);
    // 5: Generic Torznab, key and extra parameters, tags, a day's limits.
    let mut item = crate::compare_newznab::generic_item(schema.as_array().expect("schema"), "Torznab", generic[tv].name, &recorded::site_url(tv, generic[tv].name), Some(TORZNAB_KEY), Some("&extended=1"));
    item["tags"] = json!([t_tv]);
    set(&mut item, "baseSettings.queryLimit", json!(500));
    set(&mut item, "baseSettings.limitsUnit", json!("Day"));
    indexer(item, "TV feed", true);
    // 6: Newznab through FlareSolverr (tag), RSS-only profile.
    let mut item = crate::compare_newznab::generic_item(schema.as_array().expect("schema"), "Newznab", generic[nzb].name, &recorded::site_url(nzb, generic[nzb].name), Some(SITE_KEY), None);
    item["tags"] = json!([t_flare, t_anime]);
    item["appProfileId"] = json!(rss_only);
    indexer(item, "Usenet", true);
    // 7, 8: native trackers (their own code in Prowlarr), never reached.
    let mut item = schema_item(&schema, |i| i["implementation"] == "FileList", "FileList");
    set(&mut item, "username", json!("riguser"));
    set(&mut item, "passkey", json!("rigpass1"));
    indexer(item, "FileList", true);
    let mut item = schema_item(&schema, |i| i["implementation"] == "PassThePopcorn", "PassThePopcorn");
    set(&mut item, "aPIUser", json!("riguser"));
    set(&mut item, "aPIKey", json!("rigptpkey1"));
    indexer(item, "PassThePopcorn", true);
    // 9: a Generic Torznab site that fails its search; 10: one for movies, for Radarr.
    let item = crate::compare_newznab::generic_item(schema.as_array().expect("schema"), "Torznab", generic[failing].name, &recorded::site_url(failing, generic[failing].name), None, None);
    indexer(item, "Failing feed", true);
    let mut item = crate::compare_newznab::generic_item(schema.as_array().expect("schema"), "Torznab", generic[all].name, &recorded::site_url(all, generic[all].name), None, None);
    item["tags"] = json!([t_movies]);
    indexer(item, "Movies feed", true);
    // 11: torrent files to grab, for Sonarr.
    let mut item = crate::compare_newznab::generic_item(schema.as_array().expect("schema"), "Torznab", generic[grab].name, &recorded::site_url(grab, generic[grab].name), None, None);
    item["tags"] = json!([t_tv]);
    indexer(item, "Grab feed", true);
    let r = api(&rig::prowlarr_url(""), KEY, "PUT", "/api/v1/indexer/bulk", Some(&json!({"ids": enabled, "enable": true}).to_string()));
    assert_eq!(r.status / 100, 2, "enabling the indexers: {} {:.500}", r.status, r.body);
    eprintln!("indexers: {ids:?}");

    // The apps: Sonarr synced in full, Radarr add and remove only, Lidarr sync off.
    let app_schema = get("/api/v1/applications/schema");
    for (a, level, tags) in [(&apps[0], "fullSync", vec![t_tv, t_anime]), (&apps[1], "addOnly", vec![t_movies])] {
        let implementation = if a.name == "sonarr" { "Sonarr" } else { "Radarr" };
        let mut item = schema_item(&app_schema, |i| i["implementation"] == implementation, implementation);
        item["name"] = json!(implementation);
        item["syncLevel"] = json!(level);
        item["tags"] = json!(tags);
        set(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set(&mut item, "baseUrl", json!(a.url("")));
        set(&mut item, "apiKey", json!(a.key));
        add("/api/v1/applications", &item, false);
    }
    let mut lidarr = schema_item(&app_schema, |i| i["implementation"] == "Lidarr", "Lidarr");
    lidarr["name"] = json!("Lidarr");
    lidarr["syncLevel"] = json!("disabled");
    set(&mut lidarr, "prowlarrUrl", json!(PROWLARR_URL));
    set(&mut lidarr, "baseUrl", json!("http://127.0.0.1:18686"));
    set(&mut lidarr, "apiKey", json!("lidarrkey1"));
    add("/api/v1/applications", &lidarr, true);
    idle();

    // Searches that work and one that fails, a grab: history and an indexer's failure status.
    for id in [5, 9, 11] {
        let r = api(&rig::prowlarr_url(""), KEY, "GET", &format!("/api/v1/search?query=test&type=search&indexerIds={id}"), None);
        eprintln!("search through indexer {id}: {} ({} bytes)", r.status, r.body.len());
        // A grab of the first release found on the grab site.
        if id != 11 {
            continue;
        }
        if let Some(url) = r.json().as_array().and_then(|a| a.first()).and_then(|x| x["downloadUrl"].as_str()).map(str::to_string) {
            let g = crate::http::request("GET", &url, &[("X-Api-Key", KEY)], None, 30).expect("grab");
            eprintln!("grab through indexer {id}: {}", g.status);
        }
    }

    // The host settings last (the URL base takes effect at the next start only).
    let mut host = get("/api/v1/config/host");
    for (k, v) in [
        ("authenticationMethod", json!("forms")),
        ("authenticationRequired", json!("enabled")),
        ("username", json!("riguser")),
        ("password", json!("rigpassword1")),
        ("passwordConfirmation", json!("rigpassword1")),
        ("instanceName", json!("Rig Prowlarr")),
        ("urlBase", json!("/prowlarr")),
        ("proxyEnabled", json!(true)),
        ("proxyType", json!("socks5")),
        ("proxyHostname", json!("127.0.0.1")),
        ("proxyPort", json!(18184)),
        ("proxyUsername", json!("globaluser")),
        ("proxyPassword", json!("globalpass1")),
        ("proxyBypassFilter", json!("127.0.14.*,localhost")),
        ("proxyBypassLocalAddresses", json!(true)),
        ("certificateValidation", json!("disabledForLocalAddresses")),
    ] {
        assert!(host.get(k).is_some(), "host config has no {k}: {host}");
        host[k] = v;
    }
    let r = api(&rig::prowlarr_url(""), KEY, "PUT", &format!("/api/v1/config/host/{}", host["id"]), Some(&host.to_string()));
    assert_eq!(r.status / 100, 2, "host config: {} {:.500}", r.status, r.body);
    idle();

    // Prowlarr's API view of all of it.
    let mut view = serde_json::Map::new();
    for (name, path) in [
        ("indexers", "/api/v1/indexer"),
        ("applications", "/api/v1/applications"),
        ("appProfiles", "/api/v1/appprofile"),
        ("tags", "/api/v1/tag"),
        ("indexerProxies", "/api/v1/indexerproxy"),
        ("downloadClients", "/api/v1/downloadclient"),
        ("notifications", "/api/v1/notification"),
        ("host", "/api/v1/config/host"),
        ("indexerStatus", "/api/v1/indexerstatus"),
    ] {
        view.insert(name.into(), get(path));
    }

    // The backup: Prowlarr's own command, then the zip through its API.
    let r = api(&rig::prowlarr_url(""), KEY, "POST", "/api/v1/command", Some(&json!({"name": "Backup"}).to_string()));
    assert_eq!(r.status / 100, 2, "backup command: {} {:.300}", r.status, r.body);
    idle();
    let backups = get("/api/v1/system/backup");
    let newest = backups.as_array().and_then(|b| b.iter().max_by_key(|b| b["id"].as_i64())).unwrap_or_else(|| panic!("no backup listed: {backups}"));
    let path = newest["path"].as_str().expect("backup path");
    // Backups are served to a signed-in user only (forms authentication, set above), not to the key.
    let login = crate::http::request("POST", &rig::prowlarr_url("/login"), &[("Content-Type", "application/x-www-form-urlencoded")], Some("username=riguser&password=rigpassword1&rememberMe=on"), 30).expect("login");
    let cookies: Vec<&str> = login.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).filter_map(|(_, v)| v.split(';').next()).collect();
    assert!(!cookies.is_empty(), "signing in to Prowlarr: {} {:?}", login.status, login.headers);
    let cookie = cookies.join("; ");
    let (reply, zip) = crate::http::request_bytes("GET", &rig::prowlarr_url(path), &[("Cookie", &cookie)], None, 60).expect("backup download");
    assert_eq!(reply.status, 200, "GET {path}: {} {:?}", reply.status, reply.header("location"));
    assert!(zip.starts_with(b"PK\x03\x04"), "{path} is not a zip");
    eprintln!("backup {} ({} bytes, {} type)", newest["name"], zip.len(), newest["type"]);
    std::fs::write(out.join("backup.zip"), &zip).expect("write backup");
    let doc = json!({"prowlarr": version, "backup": {"name": newest["name"], "type": newest["type"], "bytes": zip.len()}, "indexerIds": ids, "api": view});
    let text = serde_json::to_string_pretty(&doc).expect("json");
    std::fs::write(out.join("api.json"), text + "\n").expect("write api view");
    println!("\nProwlarr's backup and API view are in {}", out.display());
    true
}

/// The recorded backup read by `dredgr_server::import`, checked against Prowlarr's API view of
/// the same Prowlarr (`api.json`): every table and `config.xml` setting has a use, and every row
/// and value the API shows is read the same, the secrets the API hides as `********` included
/// (there the backup must hold a value).
#[cfg(test)]
mod replay {
    use dredgr_server::import::{self, Backup, CONFIG_XML, TABLES};
    use serde_json::Value;

    use crate::rig;

    fn recorded() -> (Backup, Value) {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/import"));
        let zip = std::fs::read(dir.join("backup.zip")).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare backup`", dir.display()));
        let api: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("api.json")).expect("api.json")).expect("json");
        let scratch = std::env::temp_dir().join(format!("dredgr-import-replay-{}-{:?}.db", std::process::id(), std::thread::current().id()));
        let backup = import::read(&zip, &scratch).expect("the recorded backup reads");
        assert!(!scratch.exists(), "the scratch copy is left behind");
        (backup, api)
    }

    /// A settings value by an API field's name: a dotted path, each part matched ignoring ASCII
    /// case (the API says `aPIUser` where the database says `apiUser`); a definition's own
    /// settings under `extraFieldData`.
    fn setting<'a>(settings: &'a Value, name: &str) -> Option<&'a Value> {
        let find = |v: &'a Value, part: &str| v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(part)).map(|(_, v)| v);
        let direct = name.split('.').try_fold(settings, &find);
        direct.or_else(|| find(settings.get("extraFieldData")?, name))
    }

    /// Each field the API shows against the settings read; the differences.
    fn fields(what: &str, api: &Value, settings: &Value) -> Vec<String> {
        let mut out = Vec::new();
        for f in api["fields"].as_array().into_iter().flatten() {
            let name = f["name"].as_str().expect("field name");
            let got = setting(settings, name);
            match (&f["value"], got) {
                (Value::String(s), Some(Value::String(g))) if s == "********" && !g.is_empty() => {}
                (Value::Null, None | Some(Value::Null)) => {}
                (want, Some(g)) if want == g => {}
                // Numbers the API shows as integers that the database keeps as such too.
                (want, Some(g)) if want.as_f64().is_some() && want.as_f64() == g.as_f64() => {}
                (want, g) => out.push(format!("{what}: field {name}: API {want}, backup {g:?}")),
            }
        }
        out
    }

    fn ids(v: &Value) -> Vec<u32> {
        v.as_array().map(|a| a.iter().filter_map(|t| t.as_u64().map(|n| n as u32)).collect()).unwrap_or_default()
    }

    #[test]
    fn every_table_and_setting_has_a_use() {
        let (b, _) = recorded();
        let mut tables: Vec<&str> = b.tables.iter().map(|(n, _)| n.as_str()).collect();
        let mut known: Vec<&str> = TABLES.iter().map(|(n, _, _)| *n).collect();
        tables.sort_unstable();
        known.sort_unstable();
        assert_eq!(tables, known, "Prowlarr's tables against import::TABLES");
        for (k, _) in &b.config_xml {
            assert!(CONFIG_XML.iter().any(|(n, _, _)| n == k), "config.xml's {k} has no use in import::CONFIG_XML");
        }
        assert_eq!(b.version, format!("v{}", rig::pin("PROWLARR_VERSION")));
    }

    #[test]
    fn reads_what_prowlarrs_api_shows() {
        let (b, doc) = recorded();
        let api = &doc["api"];
        let mut diffs = Vec::new();
        let indexers = api["indexers"].as_array().expect("indexers");
        assert_eq!(b.indexers.len(), indexers.len());
        for want in indexers {
            let id = want["id"].as_u64().expect("id") as u32;
            let got = b.indexers.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("indexer {id} not read"));
            let same = got.name == want["name"].as_str().unwrap_or("")
                && got.implementation == want["implementation"].as_str().unwrap_or("")
                && got.config_contract == want["configContract"].as_str().unwrap_or("")
                && Some(got.enable) == want["enable"].as_bool()
                && Some(got.priority) == want["priority"].as_i64()
                && Some(u64::from(got.app_profile_id)) == want["appProfileId"].as_u64()
                && got.tags == ids(&want["tags"])
                && Some(u64::from(got.download_client_id)) == want["downloadClientId"].as_u64()
                && Some(got.redirect) == want["redirect"].as_bool()
                && got.added.is_some();
            if !same {
                diffs.push(format!("indexer {id}: read {got:?}"));
            }
            diffs.extend(fields(&format!("indexer {id}"), want, &got.settings));
        }
        let apps = api["applications"].as_array().expect("applications");
        assert_eq!(b.apps.len(), apps.len());
        for want in apps {
            let id = want["id"].as_u64().expect("id") as u32;
            let got = b.apps.iter().find(|a| a.id == id).unwrap_or_else(|| panic!("app {id} not read"));
            let level = ["disabled", "addOnly", "fullSync"].get(usize::from(got.sync_level)).copied();
            if got.name != want["name"].as_str().unwrap_or("") || got.implementation != want["implementation"].as_str().unwrap_or("") || level != want["syncLevel"].as_str() || got.tags != ids(&want["tags"]) {
                diffs.push(format!("app {id}: read {got:?}"));
            }
            diffs.extend(fields(&format!("app {id}"), want, &got.settings));
        }
        let profiles = api["appProfiles"].as_array().expect("appProfiles");
        assert_eq!(b.sync_profiles.len(), profiles.len());
        for want in profiles {
            let got = b.sync_profiles.iter().find(|p| Some(u64::from(p.id)) == want["id"].as_u64()).expect("profile read");
            let same = got.name == want["name"].as_str().unwrap_or("")
                && Some(got.enable_rss) == want["enableRss"].as_bool()
                && Some(got.enable_interactive_search) == want["enableInteractiveSearch"].as_bool()
                && Some(got.enable_automatic_search) == want["enableAutomaticSearch"].as_bool()
                && Some(got.minimum_seeders) == want["minimumSeeders"].as_i64();
            if !same {
                diffs.push(format!("sync profile: read {got:?}, API {want}"));
            }
        }
        let mut tags: Vec<(u32, String)> = api["tags"].as_array().expect("tags").iter().map(|t| (t["id"].as_u64().unwrap_or(0) as u32, t["label"].as_str().unwrap_or("").to_string())).collect();
        tags.sort_unstable();
        assert_eq!(b.tags, tags);
        let proxies = api["indexerProxies"].as_array().expect("indexerProxies");
        assert_eq!(b.proxies.len(), proxies.len());
        for want in proxies {
            let got = b.proxies.iter().find(|p| Some(u64::from(p.id)) == want["id"].as_u64()).expect("proxy read");
            if got.name != want["name"].as_str().unwrap_or("") || got.implementation != want["implementation"].as_str().unwrap_or("") || got.tags != ids(&want["tags"]) {
                diffs.push(format!("proxy {}: read {got:?}", got.id));
            }
            diffs.extend(fields(&format!("proxy {}", got.id), want, &got.settings));
        }
        // The host settings: from config.xml where it keeps them, else from the Config table.
        let host = api["host"].as_object().expect("host");
        let xml = |k: &str| b.config_xml.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        for (field, key) in [("apiKey", "ApiKey"), ("port", "Port"), ("urlBase", "UrlBase"), ("bindAddress", "BindAddress"), ("instanceName", "InstanceName"), ("authenticationMethod", "AuthenticationMethod"), ("enableSsl", "EnableSsl"), ("logLevel", "LogLevel")] {
            let want = match &host[field] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if !xml(key).is_some_and(|v| v.eq_ignore_ascii_case(&want)) {
                diffs.push(format!("host {field}: API {want}, config.xml {key} {:?}", xml(key)));
            }
        }
        for (key, value) in &b.config {
            let Some((field, want)) = host.iter().find(|(f, _)| f.eq_ignore_ascii_case(key)) else { continue };
            let want = match want {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if !want.eq_ignore_ascii_case(value) {
                diffs.push(format!("host {field}: API {want}, Config {key} {value}"));
            }
        }
        assert!(b.config.iter().any(|(k, _)| k == "proxypassword"), "the global proxy's password is in the Config table");
        assert!(diffs.is_empty(), "the backup read differs from Prowlarr's API:\n{}", diffs.join("\n"));
    }

    /// What the recording did, as the backup tells it: the apps' entries (Sonarr, app 1, holds
    /// indexers 5 and 11; Radarr, app 2, indexer 10), and the history: the apps' tests (RSS),
    /// three searches (one failed) and a grab.
    #[test]
    fn mappings_and_history_as_recorded() {
        let (b, doc) = recorded();
        let mut pairs: Vec<(u32, u32)> = b.mappings.iter().map(|m| (m.app_id, m.indexer_id)).collect();
        pairs.sort_unstable();
        assert_eq!(pairs, [(1, 5), (1, 11), (2, 10)]);
        assert!(b.mappings.iter().all(|m| m.remote_indexer_id > 0));
        let kinds = |k: i64| -> Vec<(u32, bool)> { b.history.iter().filter(|e| e.kind == k).map(|e| (e.indexer_id, e.successful)).collect() };
        assert_eq!(kinds(1), [(11, true)], "the grab");
        let mut queries = kinds(2);
        queries.sort_unstable();
        assert_eq!(queries, [(5, true), (9, false), (11, true)], "the searches");
        let mut tests = kinds(3);
        tests.sort_unstable();
        assert_eq!(tests, [(5, true), (10, true), (11, true)], "the apps' tests");
        // All within the recording's minutes, after every indexer was added.
        let first_added = b.indexers.iter().filter_map(|i| i.added).min().expect("added");
        assert!(b.history.iter().all(|e| e.at >= first_added && e.at - first_added < 600));
        // Limits' unit: the database's 0 and 1 are the API's Day and Hour.
        let tl = doc["api"]["indexers"].as_array().unwrap().iter().find(|i| i["id"] == 2).expect("indexer 2");
        let unit = tl["fields"].as_array().unwrap().iter().find(|f| f["name"] == "baseSettings.limitsUnit").expect("limitsUnit");
        let names: Vec<(u64, &str)> = unit["selectOptions"].as_array().unwrap().iter().map(|o| (o["value"].as_u64().unwrap(), o["name"].as_str().unwrap())).collect();
        assert_eq!(names, [(0, "Day"), (1, "Hour")]);
        assert_eq!(b.indexers[1].settings["baseSettings"]["limitsUnit"], 1);
    }
}
