//! `cargo xt compare backup`: a Prowlarr backup to read, for the importer. The pinned Prowlarr in
//! the rig gets everything a user's Prowlarr holds: tags, sync profiles, indexer proxies of each
//! kind, a download client (a blackhole folder) and a notification, indexers of every kind
//! (Cardigann public, form login, cookie and API key definitions rewritten to the mock; Generic
//! Torznab and Newznab; two native trackers) with their options (disabled, priority, sync profile,
//! tags, seeds, prefer magnet, limits, download client, redirect), real Sonarr 4 (full sync) and
//! Radarr 7 (add and remove only) synced and Lidarr (sync off, never reached), the host settings
//! (authentication, global proxy, certificate validation, URL base, instance name), a search that
//! works and one that fails. Then its own backup command, the zip downloaded through its API.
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

/// The password of Prowlarr's user in this recording (made up; proves the import of the web
/// interface's sign-in).
pub(crate) const PASSWORD: &str = "rigpassword1";

/// The Generic Torznab site's key (made up).
pub(crate) const TORZNAB_KEY: &str = "torznabkey1";

/// Upstream definitions installed with their links rewritten to the mock: (definition, kind).
pub(crate) const DEFINITIONS: [(&str, &str); 4] =
    [("1337x", "public"), ("torrentleech", "form login"), ("13city", "cookie"), ("0dayfiles-api", "API key")];

pub(crate) fn mock_url(n: usize, name: &str) -> String {
    rig::Range::Backup.site_url(n + 1, name)
}

/// Set an item's field; a select field given a string takes the option of that name.
fn set(item: &mut Value, name: &str, value: Value) {
    let fields = item["fields"].as_array_mut().expect("fields");
    let names: Vec<String> = fields.iter().filter_map(|f| f["name"].as_str().map(str::to_string)).collect();
    let field =
        fields.iter_mut().find(|f| f["name"] == name).unwrap_or_else(|| panic!("no field {name} among {names:?}"));
    let value = match (field["selectOptions"].as_array(), &value) {
        (Some(options), Value::String(s)) => options
            .iter()
            .find(|o| o["name"] == s.as_str())
            .map(|o| o["value"].clone())
            .unwrap_or_else(|| panic!("{name}: no option {s} in {options:?}")),
        _ => value,
    };
    field["value"] = value;
}

fn schema_item(schema: &Value, pick: impl Fn(&Value) -> bool, what: &str) -> Value {
    schema
        .as_array()
        .and_then(|s| s.iter().find(|i| pick(i)))
        .unwrap_or_else(|| panic!("{what} is not in Prowlarr's schema"))
        .clone()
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
        let busy = get("/api/v1/command")
            .as_array()
            .is_some_and(|a| a.iter().any(|c| matches!(c["status"].as_str(), Some("queued" | "started"))));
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

/// The Generic sites among `compare_sync::generic_sites`: (TV, Newznab, failing, movies, grab).
pub(crate) const GENERIC: (usize, usize, usize, usize, usize) = (0, 3, 1, 4, 5);

/// The Generic Torznab and Newznab sites of the recording, set on the mock: synctv answers with
/// its key, syncmovies is left unset (its searches fail), syncoff has torrent files to grab.
pub(crate) fn generic_sites() {
    let generic = recorded::generic_sites();
    let (tv, nzb, _failing, all, grab) = GENERIC;
    let mut tv_site = recorded::mock_site(&generic[tv]);
    tv_site["routes"][0]["query"] = json!(format!("t=caps&apikey={TORZNAB_KEY}"));
    crate::baseline::set_site(generic[tv].name, tv_site);
    crate::baseline::set_site(generic[nzb].name, recorded::mock_site(&generic[nzb]));
    crate::baseline::set_site(generic[all].name, recorded::mock_site(&generic[all]));
    // A site with torrent files to grab (`compare limits`' site; its releases are TV).
    crate::baseline::set_site(
        generic[grab].name,
        crate::compare_limits::site_config(&recorded::site_url(grab, generic[grab].name), false),
    );
}

/// The recording's definitions, their links rewritten to the mock, into `custom`.
pub(crate) fn write_definitions(custom: &std::path::Path) {
    std::fs::create_dir_all(custom).expect("custom definitions dir");
    let sources = crate::corpus::sources();
    for (n, (id, _)) in DEFINITIONS.iter().enumerate() {
        let src = sources
            .iter()
            .find(|s| s.id == *id)
            .unwrap_or_else(|| panic!("{id} is not among the upstream definitions"));
        std::fs::write(custom.join(format!("{id}.yml")), definition_text(n, &src.text)).expect("write definition");
    }
}

/// A recording definition's text as installed: its links rewritten to its mock site.
pub(crate) fn definition_text(n: usize, upstream: &str) -> String {
    let id = DEFINITIONS[n].0;
    crate::corpus::rewrite_links(upstream, &mock_url(n, id)).unwrap_or_else(|| panic!("{id}: no links"))
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let out = rig::root().join(format!("verify/golden/prowlarr-{version}/import"));
    std::fs::create_dir_all(&out).expect("golden dir");
    let generic = recorded::generic_sites();
    let (tv, nzb, failing, all, grab) = GENERIC;
    generic_sites();

    let dir = rig::run_dir().join("compare-backup");
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("prowlarr");
    write_definitions(&data.join("Definitions/Custom"));
    std::fs::write(data.join("config.xml"), format!("<Config>\n  <ApiKey>{KEY}</ApiKey>\n</Config>\n"))
        .expect("config.xml");
    let prowlarr = rig::start_prowlarr_at(&data);
    assert_eq!(prowlarr.key, KEY, "Prowlarr replaced the API key written before its first start");
    eprintln!("Prowlarr {} is up", prowlarr.version);
    // The apps' keys are fixed the same way: Prowlarr keeps them in the backup.
    let apps = ["sonarr", "radarr"].map(|app| {
        let at = dir.join(app);
        std::fs::create_dir_all(&at).expect("app dir");
        std::fs::write(
            at.join("config.xml"),
            format!("<Config>\n  <ApiKey>importrig{app}key-not-a-secret</ApiKey>\n</Config>\n"),
        )
        .expect("app config.xml");
        let a = rig::start_arr(app, &at, false);
        assert!(a.key.starts_with("importrig"), "{app} replaced the API key written before its first start");
        a
    });

    let tag = |label: &str| add("/api/v1/tag", &json!({"label": label}), false);
    let (t_movies, t_tv, t_proxied, t_flare, t_anime, t_public) =
        (tag("movies"), tag("tv"), tag("proxied"), tag("flare"), tag("anime"), tag("public"));
    let interactive = add(
        "/api/v1/appprofile",
        &json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}),
        false,
    );
    let rss_only = add(
        "/api/v1/appprofile",
        &json!({"name": "RSS only", "enableRss": true, "enableAutomaticSearch": false, "enableInteractiveSearch": false, "minimumSeeders": 1}),
        false,
    );

    // Indexer proxies, a download client, a notification: none of them is there (forceSave).
    // Prowlarr tests a proxy even so, through a tunnel to a site of its own: each proxy port gets
    // a fake proxy that tunnels to the mock's HTTPS port, and certificates are not checked while
    // the proxies are added (the setting is put back below).
    for port in [18181, 18182, 18183] {
        fake_proxy(port);
    }
    crate::baseline::set_site(
        "proxytest",
        json!({"kind": "xml", "total": 0, "host": "prowlarr.servarr.com", "fallback": {"status": 200, "content_type": "application/json", "body": "{}"}}),
    );
    let mut host = get("/api/v1/config/host");
    host["certificateValidation"] = json!("disabled");
    let r = api(
        &rig::prowlarr_url(""),
        KEY,
        "PUT",
        &format!("/api/v1/config/host/{}", host["id"]),
        Some(&host.to_string()),
    );
    assert_eq!(r.status / 100, 2, "host config: {} {:.500}", r.status, r.body);
    let proxy_schema = get("/api/v1/indexerproxy/schema");
    for (implementation, port, tags) in
        [("Http", 18181, vec![t_proxied]), ("Socks5", 18182, vec![t_proxied, t_anime]), ("Socks4", 18183, vec![])]
    {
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
    crate::baseline::set_site(
        "flaresolverr",
        json!({"kind": "xml", "total": 0, "fallback": {"status": 200, "content_type": "application/json", "body": solved.to_string()}}),
    );
    set(&mut flare, "host", json!(format!("http://127.0.0.1:{}/site/flaresolverr/", rig::MOCK_PORT)));
    set(&mut flare, "requestTimeout", json!(45));
    add("/api/v1/indexerproxy", &flare, true);
    // Outside the user's home: Prowlarr keeps the path in the backup.
    let folder = std::env::temp_dir().join("dredgr-backup-blackhole");
    std::fs::create_dir_all(&folder).expect("blackhole folder");
    let mut client = schema_item(
        &get("/api/v1/downloadclient/schema"),
        |i| i["implementation"] == "TorrentBlackhole",
        "TorrentBlackhole",
    );
    client["name"] = json!("Blackhole");
    client["enable"] = json!(true);
    set(&mut client, "torrentFolder", json!(folder));
    let client = add("/api/v1/downloadclient", &client, true);
    let mut notification =
        schema_item(&get("/api/v1/notification/schema"), |i| i["implementation"] == "Webhook", "Webhook");
    notification["name"] = json!("Webhook");
    notification["onGrab"] = json!(true);
    crate::baseline::set_site(
        "webhook",
        json!({"kind": "xml", "total": 0, "fallback": {"status": 200, "content_type": "text/plain", "body": ""}}),
    );
    set(&mut notification, "url", json!(format!("http://127.0.0.1:{}/site/webhook/", rig::MOCK_PORT)));
    add("/api/v1/notification", &notification, true);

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
    let mut item = crate::compare_newznab::generic_item(
        schema.as_array().expect("schema"),
        "Torznab",
        generic[tv].name,
        &recorded::site_url(tv, generic[tv].name),
        Some(TORZNAB_KEY),
        Some("&extended=1"),
    );
    item["tags"] = json!([t_tv]);
    set(&mut item, "baseSettings.queryLimit", json!(500));
    set(&mut item, "baseSettings.limitsUnit", json!("Day"));
    indexer(item, "TV feed", true);
    // 6: Newznab through FlareSolverr (tag), RSS-only profile.
    let mut item = crate::compare_newznab::generic_item(
        schema.as_array().expect("schema"),
        "Newznab",
        generic[nzb].name,
        &recorded::site_url(nzb, generic[nzb].name),
        Some(SITE_KEY),
        None,
    );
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
    let item = crate::compare_newznab::generic_item(
        schema.as_array().expect("schema"),
        "Torznab",
        generic[failing].name,
        &recorded::site_url(failing, generic[failing].name),
        None,
        None,
    );
    indexer(item, "Failing feed", true);
    let mut item = crate::compare_newznab::generic_item(
        schema.as_array().expect("schema"),
        "Torznab",
        generic[all].name,
        &recorded::site_url(all, generic[all].name),
        None,
        None,
    );
    item["tags"] = json!([t_movies]);
    indexer(item, "Movies feed", true);
    // 11: torrent files to grab, for Sonarr.
    let mut item = crate::compare_newznab::generic_item(
        schema.as_array().expect("schema"),
        "Torznab",
        generic[grab].name,
        &recorded::site_url(grab, generic[grab].name),
        None,
        None,
    );
    item["tags"] = json!([t_tv]);
    indexer(item, "Grab feed", true);
    let r = api(
        &rig::prowlarr_url(""),
        KEY,
        "PUT",
        "/api/v1/indexer/bulk",
        Some(&json!({"ids": enabled, "enable": true}).to_string()),
    );
    assert_eq!(r.status / 100, 2, "enabling the indexers: {} {:.500}", r.status, r.body);
    eprintln!("indexers: {ids:?}");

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

    for id in [5, 9, 11] {
        let r = api(
            &rig::prowlarr_url(""),
            KEY,
            "GET",
            &format!("/api/v1/search?query=test&type=search&indexerIds={id}"),
            None,
        );
        eprintln!("search through indexer {id}: {} ({} bytes)", r.status, r.body.len());
        if id != 11 {
            continue;
        }
        if let Some(url) =
            r.json().as_array().and_then(|a| a.first()).and_then(|x| x["downloadUrl"].as_str()).map(str::to_string)
        {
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
        ("password", json!(PASSWORD)),
        ("passwordConfirmation", json!(PASSWORD)),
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
        // Not Prowlarr's default (30), so its Config table holds it.
        ("historyCleanupDays", json!(45)),
        // Not Prowlarr's defaults (Backups, 7, 28): the scheduled backups' settings. A
        // relative folder is under Prowlarr's data folder.
        ("backupFolder", json!("RigBackups")),
        ("backupInterval", json!(3)),
        ("backupRetention", json!(60)),
    ] {
        assert!(host.get(k).is_some(), "host config has no {k}: {host}");
        host[k] = v;
    }
    let r = api(
        &rig::prowlarr_url(""),
        KEY,
        "PUT",
        &format!("/api/v1/config/host/{}", host["id"]),
        Some(&host.to_string()),
    );
    assert_eq!(r.status / 100, 2, "host config: {} {:.500}", r.status, r.body);
    idle();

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

    let r = api(&rig::prowlarr_url(""), KEY, "POST", "/api/v1/command", Some(&json!({"name": "Backup"}).to_string()));
    assert_eq!(r.status / 100, 2, "backup command: {} {:.300}", r.status, r.body);
    idle();
    let backups = get("/api/v1/system/backup");
    let newest = backups
        .as_array()
        .and_then(|b| b.iter().max_by_key(|b| b["id"].as_i64()))
        .unwrap_or_else(|| panic!("no backup listed: {backups}"));
    let path = newest["path"].as_str().expect("backup path");
    // Backups are served to a signed-in user only (forms authentication, set above), not to the key.
    let login = crate::http::request(
        "POST",
        &rig::prowlarr_url("/login"),
        &[("Content-Type", "application/x-www-form-urlencoded")],
        Some(&format!("username=riguser&password={PASSWORD}&rememberMe=on")),
        30,
    )
    .expect("login");
    let cookies: Vec<&str> = login
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, v)| v.split(';').next())
        .collect();
    assert!(!cookies.is_empty(), "signing in to Prowlarr: {} {:?}", login.status, login.headers);
    let cookie = cookies.join("; ");
    let (reply, zip) = crate::http::request_bytes("GET", &rig::prowlarr_url(path), &[("Cookie", &cookie)], None, 60)
        .expect("backup download");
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

    pub(super) fn recorded() -> (Backup, Value) {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/import"));
        let zip = std::fs::read(dir.join("backup.zip"))
            .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare backup`", dir.display()));
        let api: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("api.json")).expect("api.json")).expect("json");
        let scratch = std::env::temp_dir().join(format!(
            "dredgr-import-replay-{}-{:?}.db",
            std::process::id(),
            std::thread::current().id()
        ));
        let backup = import::read(&zip, &scratch).expect("the recorded backup reads");
        assert!(!scratch.exists(), "the scratch copy is left behind");
        (backup, api)
    }

    /// A settings value by an API field's name: a dotted path, each part matched ignoring ASCII
    /// case (the API says `aPIUser` where the database says `apiUser`); a definition's own
    /// settings under `extraFieldData`.
    fn setting<'a>(settings: &'a Value, name: &str) -> Option<&'a Value> {
        let find = |v: &'a Value, part: &str| {
            v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(part)).map(|(_, v)| v)
        };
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
            if got.name != want["name"].as_str().unwrap_or("")
                || got.implementation != want["implementation"].as_str().unwrap_or("")
                || level != want["syncLevel"].as_str()
                || got.tags != ids(&want["tags"])
            {
                diffs.push(format!("app {id}: read {got:?}"));
            }
            diffs.extend(fields(&format!("app {id}"), want, &got.settings));
        }
        let profiles = api["appProfiles"].as_array().expect("appProfiles");
        assert_eq!(b.sync_profiles.len(), profiles.len());
        for want in profiles {
            let got =
                b.sync_profiles.iter().find(|p| Some(u64::from(p.id)) == want["id"].as_u64()).expect("profile read");
            let same = got.name == want["name"].as_str().unwrap_or("")
                && Some(got.enable_rss) == want["enableRss"].as_bool()
                && Some(got.enable_interactive_search) == want["enableInteractiveSearch"].as_bool()
                && Some(got.enable_automatic_search) == want["enableAutomaticSearch"].as_bool()
                && Some(got.minimum_seeders) == want["minimumSeeders"].as_i64();
            if !same {
                diffs.push(format!("sync profile: read {got:?}, API {want}"));
            }
        }
        let mut tags: Vec<(u32, String)> = api["tags"]
            .as_array()
            .expect("tags")
            .iter()
            .map(|t| (t["id"].as_u64().unwrap_or(0) as u32, t["label"].as_str().unwrap_or("").to_string()))
            .collect();
        tags.sort_unstable();
        assert_eq!(b.tags, tags);
        let proxies = api["indexerProxies"].as_array().expect("indexerProxies");
        assert_eq!(b.proxies.len(), proxies.len());
        for want in proxies {
            let got = b.proxies.iter().find(|p| Some(u64::from(p.id)) == want["id"].as_u64()).expect("proxy read");
            if got.name != want["name"].as_str().unwrap_or("")
                || got.implementation != want["implementation"].as_str().unwrap_or("")
                || got.tags != ids(&want["tags"])
            {
                diffs.push(format!("proxy {}: read {got:?}", got.id));
            }
            diffs.extend(fields(&format!("proxy {}", got.id), want, &got.settings));
        }
        let notifications = api["notifications"].as_array().expect("notifications");
        assert_eq!(b.notifications.len(), notifications.len());
        for want in notifications {
            let got = b
                .notifications
                .iter()
                .find(|n| Some(u64::from(n.id)) == want["id"].as_u64())
                .expect("notification read");
            let flags = [
                ("onHealthIssue", got.on_health_issue),
                ("includeHealthWarnings", got.include_health_warnings),
                ("onHealthRestored", got.on_health_restored),
                ("onGrab", got.on_grab),
                ("onApplicationUpdate", got.on_application_update),
            ];
            if got.name != want["name"].as_str().unwrap_or("")
                || got.implementation != want["implementation"].as_str().unwrap_or("")
                || flags.iter().any(|(f, v)| want[*f].as_bool() != Some(*v))
            {
                diffs.push(format!("notification {}: read {got:?}", got.id));
            }
            diffs.extend(fields(&format!("notification {}", got.id), want, &got.settings));
        }
        // The host settings: from config.xml where it keeps them, else from the Config table.
        let host = api["host"].as_object().expect("host");
        let xml = |k: &str| b.config_xml.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        for (field, key) in [
            ("apiKey", "ApiKey"),
            ("port", "Port"),
            ("urlBase", "UrlBase"),
            ("bindAddress", "BindAddress"),
            ("instanceName", "InstanceName"),
            ("authenticationMethod", "AuthenticationMethod"),
            ("enableSsl", "EnableSsl"),
            ("logLevel", "LogLevel"),
        ] {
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
        assert!(
            b.config.iter().any(|(k, _)| k == "proxypassword"),
            "the global proxy's password is in the Config table"
        );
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
        let kinds = |k: i64| -> Vec<(u32, bool)> {
            b.history.iter().filter(|e| e.kind == k).map(|e| (e.indexer_id, e.successful)).collect()
        };
        assert_eq!(kinds(1), [(11, true)], "the grab");
        let mut queries = kinds(2);
        queries.sort_unstable();
        assert_eq!(queries, [(5, true), (9, false), (11, true)], "the searches");
        let mut tests = kinds(3);
        tests.sort_unstable();
        assert_eq!(tests, [(5, true), (10, true), (11, true)], "the apps' tests");
        let first_added = b.indexers.iter().filter_map(|i| i.added).min().expect("added");
        assert!(
            b.history.iter().all(|e| e.at >= first_added && e.at - first_added < 600),
            "history within the recording's minutes, after every indexer was added"
        );
        // Limits' unit: the database's 0 and 1 are the API's Day and Hour.
        let tl = doc["api"]["indexers"].as_array().unwrap().iter().find(|i| i["id"] == 2).expect("indexer 2");
        let unit = tl["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "baseSettings.limitsUnit")
            .expect("limitsUnit");
        let names: Vec<(u64, &str)> = unit["selectOptions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| (o["value"].as_u64().unwrap(), o["name"].as_str().unwrap()))
            .collect();
        assert_eq!(names, [(0, "Day"), (1, "Hour")]);
        assert_eq!(b.indexers[1].settings["baseSettings"]["limitsUnit"], 1);
    }
}

/// What `import::plan` makes of the recorded backup, against Prowlarr's own API
/// view of the same indexers and apps; and Prowlarr's order of a select's options against every
/// select of the corpus run's recorded schemas.
#[cfg(test)]
pub(crate) mod plan_replay {
    use std::path::PathBuf;
    use std::sync::Arc;

    use dredgr_server::catalogue::{Catalogue, Summary};
    use dredgr_server::import::plan::{self, Outcome, Plan, prowlarr_order};
    use serde_json::Value;

    use super::replay::recorded;
    use crate::rig;

    pub(super) fn upstream() -> PathBuf {
        rig::root().join("vendor/indexers/definitions/v11")
    }

    pub(crate) fn planned() -> (dredgr_server::import::Backup, Value, Plan, Catalogue) {
        let (b, api) = recorded();
        let catalogue = Catalogue::new(vec![upstream()]);
        let now = b.history.iter().map(|e| e.at).max().expect("history") + 60;
        let p = plan::plan(&b, |id| catalogue.find(id), now);
        (b, api, p, catalogue)
    }

    fn field<'a>(item: &'a Value, name: &str) -> Option<&'a Value> {
        item["fields"].as_array()?.iter().find(|f| f["name"] == name)
    }

    fn value<'a>(item: &'a Value, name: &str) -> &'a Value {
        field(item, name).map_or(&Value::Null, |f| &f["value"])
    }

    /// A masked API value (`********`) is the backup's.
    fn shown(want: &Value, raw: &Value) -> Value {
        if want == "********" { raw.clone() } else { want.clone() }
    }

    #[test]
    fn imports_what_prowlarr_holds() {
        let (b, doc, p, _catalogue) = planned();
        let api = &doc["api"];
        let mut diffs = Vec::new();
        let ids: Vec<u32> = p.indexers.iter().map(|i| i.id).collect();
        assert_eq!(
            ids,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            "every indexer, the native trackers FileList (7) and PassThePopcorn (8) too"
        );
        let switched_off: [u32; 0] = [];
        for got in &p.indexers {
            let want = api["indexers"].as_array().unwrap().iter().find(|i| i["id"] == got.id).expect("in the API view");
            let raw = &b.indexers.iter().find(|i| i.id == got.id).unwrap().settings;
            let what = format!("indexer {}", got.id);
            let o = &got.options;
            let num = |n: &str| value(want, n).as_u64().map(|v| v as u32);
            let usenet = want["protocol"] == "usenet";
            let checks: Vec<(&str, bool)> = vec![
                ("name", want["name"] == got.name.as_str()),
                ("enable", o.enable == (want["enable"].as_bool().unwrap() && !switched_off.contains(&got.id))),
                ("priority", want["priority"].as_u64() == Some(u64::from(o.priority))),
                ("profile", want["appProfileId"].as_u64() == Some(u64::from(got.sync_profile))),
                (
                    "tags",
                    want["tags"].as_array().unwrap().iter().map(|t| t.as_u64().unwrap() as u32).collect::<Vec<_>>()
                        == got.tags,
                ),
                ("redirect", want["redirect"].as_bool() == Some(o.redirect_on(usenet))),
                // A native tracker's null is its first address (Prowlarr's default).
                (
                    "baseUrl",
                    value(want, "baseUrl") == got.base_url.as_str()
                        || (value(want, "baseUrl").is_null()
                            && got
                                .native
                                .as_deref()
                                .and_then(dredgr_native::spec)
                                .is_some_and(|s| s.links[0] == got.base_url)),
                ),
                ("queryLimit", num("baseSettings.queryLimit") == o.query_limit),
                ("grabLimit", num("baseSettings.grabLimit") == o.grab_limit),
                (
                    "limitsUnit",
                    value(want, "baseSettings.limitsUnit").as_u64()
                        == Some(if o.limits_unit == dredgr_server::config::LimitsUnit::Hour { 1 } else { 0 }),
                ),
                ("appMinimumSeeders", num("torrentBaseSettings.appMinimumSeeders") == o.minimum_seeders),
                ("seedRatio", value(want, "torrentBaseSettings.seedRatio").as_f64() == o.seed_ratio),
                ("seedTime", num("torrentBaseSettings.seedTime") == o.seed_time_minutes),
                ("packSeedTime", num("torrentBaseSettings.packSeedTime") == o.pack_seed_time_minutes),
                (
                    "preferMagnetUrl",
                    value(want, "torrentBaseSettings.preferMagnetUrl").as_bool().unwrap_or(false)
                        == o.prefer_magnet_url,
                ),
            ];
            diffs.extend(checks.into_iter().filter(|(_, ok)| !ok).map(|(n, _)| {
                format!("{what}: {n}: API {want:?}", want = field(want, n).map(|f| &f["value"]).unwrap_or(&want[n]))
            }));
            match (&got.torznab, &got.newznab, &got.definition) {
                // A native tracker: each of its settings as Prowlarr's API shows it (the field's
                // name without case: `aPIUser` is the stored `apiUser`), a masked one the backup's.
                (None, None, None) if got.native.is_some() => {
                    let spec = dredgr_native::spec(got.native.as_deref().unwrap()).expect("a native tracker");
                    assert_eq!(want["implementation"], spec.implementation, "{what}: kind");
                    for st in spec.settings {
                        let f = want["fields"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|f| f["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(st.name)))
                            .unwrap_or_else(|| panic!("{what}: Prowlarr shows no field {}", st.name));
                        let theirs = shown(&f["value"], &raw[st.name]);
                        let theirs = match &theirs {
                            Value::Bool(b) => Some(b.to_string()),
                            Value::String(t) if !t.is_empty() => Some(t.clone()),
                            _ => None,
                        };
                        let ours = got.settings.iter().find(|(n, _)| n == st.name).map(|(_, v)| v.clone());
                        if ours != theirs {
                            diffs.push(format!("{what}: setting {}: API {theirs:?}, imported {ours:?}", st.name));
                        }
                    }
                }
                (t, n, None) => {
                    let g = t.as_ref().or(n.as_ref()).expect("a generic kind");
                    assert_eq!(
                        (t.is_some(), n.is_some()),
                        (want["implementation"] == "Torznab", want["implementation"] == "Newznab"),
                        "{what}: kind"
                    );
                    let key = shown(value(want, "apiKey"), &raw["apiKey"]);
                    let key = key.as_str().filter(|k| !k.is_empty());
                    if value(want, "apiPath") != g.api_path.as_str()
                        || key != g.api_key.as_deref()
                        || value(want, "additionalParameters").as_str().filter(|a| !a.is_empty())
                            != g.additional_parameters.as_deref()
                    {
                        diffs.push(format!(
                            "{what}: generic settings {:?}",
                            (&g.api_path, &g.api_key, &g.additional_parameters)
                        ));
                    }
                }
                (None, None, Some(path)) => {
                    let def = Catalogue::new(vec![upstream()]).describe(path).expect("definition");
                    assert_eq!(value(want, "definitionFile"), def.id.as_str());
                    for d in def.settings.iter().filter(|d| !d.kind.starts_with("info")) {
                        let f = field(want, &d.name)
                            .unwrap_or_else(|| panic!("{what}: Prowlarr shows no field {}", d.name));
                        let ours = got.settings.iter().find(|(n, _)| n == &d.name).map(|(_, v)| v.as_str());
                        let ok = match d.kind.as_str() {
                            // The option Prowlarr shows: the label at the value's place in its list.
                            "select" => {
                                let at = f["value"].as_u64().expect("an index") as usize;
                                let label = f["selectOptions"][at]["name"].as_str();
                                ours.and_then(|k| d.options.iter().find(|(o, _)| o == k)).map(|(_, l)| l.as_str())
                                    == label
                            }
                            "checkbox" => ours == Some(if f["value"] == true { "true" } else { "false" }),
                            _ => {
                                let raw = raw["extraFieldData"].get(&d.name).cloned().unwrap_or(Value::Null);
                                ours == shown(&f["value"], &raw).as_str()
                            }
                        };
                        if !ok {
                            diffs.push(format!("{what}: setting {}: API {}, imported {ours:?}", d.name, f["value"]));
                        }
                    }
                }
                _ => panic!("{what}: two kinds"),
            }
        }
        assert_eq!(p.apps.iter().map(|a| a.id).collect::<Vec<_>>(), [1, 2, 3], "Sonarr, Radarr and Lidarr");
        for got in &p.apps {
            let want =
                api["applications"].as_array().unwrap().iter().find(|a| a["id"] == got.id).expect("in the API view");
            let raw = &b.apps.iter().find(|a| a.id == got.id).unwrap().settings;
            let cats = |n: &str| {
                value(want, n)
                    .as_array()
                    .map(|a| a.iter().map(|c| c.as_u64().unwrap() as u32).collect::<Vec<_>>())
                    .unwrap_or_default()
            };
            let checks = [
                ("name", want["name"] == got.name.as_str()),
                ("kind", want["implementation"].as_str().map(str::to_lowercase).as_deref() == Some(got.kind.word())),
                ("level", want["syncLevel"] == got.level.word()),
                ("baseUrl", value(want, "baseUrl") == got.base_url.as_str()),
                ("apiKey", shown(value(want, "apiKey"), &raw["apiKey"]) == got.api_key.as_str()),
                ("prowlarrUrl", value(want, "prowlarrUrl") == got.dredgr_url.as_str()),
                ("syncCategories", cats("syncCategories") == got.sync_categories),
                ("animeSyncCategories", cats("animeSyncCategories") == got.anime_categories),
                (
                    "tags",
                    want["tags"].as_array().unwrap().iter().map(|t| t.as_u64().unwrap() as u32).collect::<Vec<_>>()
                        == got.tags,
                ),
            ];
            diffs.extend(checks.into_iter().filter(|(_, ok)| !ok).map(|(n, _)| format!("app {}: {n}", got.id)));
        }
        let key = dredgr_server::store::apps::key_digest(super::KEY);
        let mut pairs = Vec::new();
        for (app, entries) in &p.entries {
            for e in entries {
                assert_eq!(e.key, key, "the key Prowlarr wrote into the app's entry");
                let m = b.mappings.iter().find(|m| m.app_id == *app && m.indexer_id == e.indexer).expect("a mapping");
                assert_eq!(e.entry, u64::from(m.remote_indexer_id), "Prowlarr's mapping");
                pairs.push((*app, e.indexer));
            }
        }
        pairs.sort_unstable();
        assert_eq!(pairs, [(1, 5), (1, 11), (2, 10)]);
        let counted = |grab: bool| {
            p.uses.iter().filter(|u| (u.1 == dredgr_server::limits::Use::Grab) == grab).map(|u| u.0).collect::<Vec<_>>()
        };
        let mut queries = counted(false);
        queries.sort_unstable();
        assert_eq!(
            (counted(true), queries),
            (vec![11], vec![5, 5, 9, 10, 11, 11]),
            "every recorded request of an imported indexer counts against its limits"
        );
        assert!(p.uses.windows(2).all(|w| w[0].2 <= w[1].2), "oldest first");
        let shown_proxies = api["indexerProxies"].as_array().expect("proxies");
        assert_eq!(p.proxies.len(), shown_proxies.len());
        for want in shown_proxies {
            let got = p.proxies.iter().find(|c| u64::from(c.id) == want["id"].as_u64().expect("id")).expect("imported");
            let raw = &b.proxies.iter().find(|r| r.id == got.id).expect("in the backup").settings;
            let what = format!("proxy {}", got.id);
            let tags: Vec<u32> =
                want["tags"].as_array().expect("tags").iter().map(|t| t.as_u64().expect("tag") as u32).collect();
            let kind = want["implementation"].as_str().expect("implementation").to_lowercase();
            let mut checks = vec![
                ("name", want["name"] == got.name.as_str()),
                ("kind", kind == got.via.word()),
                ("tags", tags == got.tags),
            ];
            match (got.via.proxy(), got.via.solver()) {
                (Some(x), None) => checks.extend([
                    ("host", value(want, "host") == x.host.as_str()),
                    ("port", value(want, "port").as_u64() == Some(u64::from(x.port))),
                    ("username", value(want, "username") == x.username.as_str()),
                    ("password", shown(value(want, "password"), &raw["password"]) == x.password.as_str()),
                ]),
                (None, Some(s)) => checks.extend([
                    ("host", value(want, "host") == s.url.as_str()),
                    ("requestTimeout", value(want, "requestTimeout").as_u64() == Some(s.timeout.as_secs())),
                ]),
                _ => panic!("{what}: neither kind"),
            }
            diffs.extend(checks.into_iter().filter(|(_, ok)| !ok).map(|(n, _)| format!("{what}: {n}: API {want}")));
        }
        let shown_hooks = api["notifications"].as_array().expect("notifications");
        assert_eq!(p.webhooks.len(), shown_hooks.iter().filter(|n| n["implementation"] == "Webhook").count());
        for want in shown_hooks {
            let got =
                p.webhooks.iter().find(|w| u64::from(w.id) == want["id"].as_u64().expect("id")).expect("imported");
            let what = format!("webhook {}", got.id);
            let checks = [
                ("name", want["name"] == got.name.as_str()),
                ("url", value(want, "url") == got.url.as_str()),
                ("method", value(want, "method").as_u64() == Some(if got.put { 2 } else { 1 })),
                ("username", value(want, "username").as_str().unwrap_or("") == got.username),
                ("onHealthIssue", want["onHealthIssue"] == got.on_health_issue),
                ("onHealthRestored", want["onHealthRestored"] == got.on_health_restored),
                ("includeHealthWarnings", want["includeHealthWarnings"] == got.include_health_warnings),
                ("onGrab", want["onGrab"] == got.on_grab),
                ("tags", want["tags"] == serde_json::json!(got.tags)),
            ];
            diffs.extend(checks.into_iter().filter(|(_, ok)| !ok).map(|(n, _)| format!("{what}: {n}: API {want}")));
            let notes: Vec<&str> = p
                .notes
                .iter()
                .filter(|n| n.subject == format!("notification {} ({})", got.id, got.name))
                .map(|n| n.why.as_str())
                .collect();
            assert!(
                notes.is_empty(),
                "{what} wants grab events only, which dredgr sends: nothing to report, yet {notes:?}"
            );
        }
        let host = &api["host"];
        let global = p
            .settings
            .iter()
            .find(|(n, _)| *n == dredgr_server::settings::Name::GlobalProxy)
            .map(|(_, v)| dredgr_server::proxy::Global::from_text(v).expect("a proxy"))
            .expect("the global proxy imported");
        let g = &*global.proxy;
        let bypass: Vec<String> =
            host["proxyBypassFilter"].as_str().expect("bypass").split(',').map(str::to_string).collect();
        let checks = [
            ("proxyEnabled", host["proxyEnabled"] == true),
            ("proxyType", host["proxyType"] == g.kind.word()),
            ("proxyHostname", host["proxyHostname"] == g.host.as_str()),
            ("proxyPort", host["proxyPort"].as_u64() == Some(u64::from(g.port))),
            ("proxyUsername", host["proxyUsername"] == g.username.as_str()),
            ("proxyPassword", host["proxyPassword"] == g.password.as_str()),
            ("proxyBypassFilter", bypass == global.bypass),
            ("proxyBypassLocalAddresses", host["proxyBypassLocalAddresses"] == global.bypass_local),
        ];
        diffs.extend(
            checks.into_iter().filter(|(_, ok)| !ok).map(|(n, _)| format!("the global proxy: {n}: API {}", host[n])),
        );
        assert_eq!(p.api_key.as_deref(), Some(super::KEY));
        let settings: Vec<&str> = p.settings.iter().map(|(n, _)| n.key()).collect();
        assert_eq!(
            settings,
            [
                "listen",
                "urlBase",
                "authenticationMethod",
                "authenticationRequired",
                "certificateValidation",
                "historyDays",
                "backupIntervalDays",
                "backupRetentionDays",
                "globalProxy"
            ]
        );
        let values: Vec<&str> = p.settings.iter().take(8).map(|(_, v)| v.as_str()).collect();
        assert_eq!(
            values,
            ["0.0.0.0:9696", "/prowlarr", "forms", "enabled", "disabledForLocalAddresses", "45", "3", "60"]
        );
        // Prowlarr's API answer carries the user's password hash; dredgr's never does.
        assert_eq!(
            (&host["authenticationMethod"], &host["authenticationRequired"], &host["allowedHosts"]),
            (&serde_json::json!("forms"), &serde_json::json!("enabled"), &serde_json::json!(""))
        );
        let user = p.user.as_ref().expect("Prowlarr's user imported");
        assert_eq!(host["username"], user.username.as_str());
        let text = user.hash.text();
        assert!(
            text.starts_with("pbkdf2-sha512$10000$")
                && text.ends_with(&format!("${}", host["password"].as_str().expect("hash"))),
            "{}",
            text.len()
        );
        assert!(
            user.hash.verify(super::PASSWORD) && user.hash.outdated(),
            "the recording's password signs in, and is rehashed at the first sign-in"
        );
        assert!(!user.hash.verify("rigpassword2") && !user.hash.verify(""), "another password does not");
        assert_eq!(host["historyCleanupDays"], 45, "the days of history kept, as Prowlarr's API shows them");
        assert_eq!(
            (&host["backupInterval"], &host["backupRetention"], &host["backupFolder"]),
            (&serde_json::json!(3), &serde_json::json!(60), &serde_json::json!("RigBackups")),
            "the scheduled backups' settings"
        );
        assert_eq!(p.tags, b.tags);
        assert_eq!(
            p.profiles
                .iter()
                .map(|q| (
                    q.id,
                    q.name.as_str(),
                    q.profile.rss,
                    q.profile.automatic,
                    q.profile.interactive,
                    q.profile.minimum_seeders
                ))
                .collect::<Vec<_>>(),
            [
                (1, "Standard", true, true, true, 1),
                (2, "Interactive", false, false, true, 7),
                (3, "RSS only", true, false, false, 1)
            ]
        );
        assert!(diffs.is_empty(), "the import differs from Prowlarr's view:\n{}", diffs.join("\n"));
        let mut report: Vec<(String, Outcome)> = p.notes.iter().map(|n| (n.subject.clone(), n.outcome)).collect();
        report.sort_by(|a, b| a.0.cmp(&b.0));
        let not = Outcome::NotImported;
        let changed = Outcome::Changed;
        let want: Vec<(&str, Outcome)> = vec![
            ("backup folder", not),
            ("config.xml BindAddress", changed),
            ("config.xml LogLevel", changed),
            ("indexer 4 (0DayFiles)", changed),
            ("table DownloadClients", not),
        ];
        let got: Vec<(&str, Outcome)> = report.iter().map(|(s, o)| (s.as_str(), *o)).collect();
        assert_eq!(got, want, "the report:\n{:#?}", p.notes);
    }

    /// Prowlarr keeps a select as the option's place in its own order: the order every recorded
    /// schema of the corpus run shows, predicted from the keys.
    #[test]
    fn selects_in_prowlarrs_order() {
        let version = rig::pin("PROWLARR_VERSION");
        let corpus = rig::root().join(format!("verify/golden/prowlarr-{version}/corpus"));
        let catalogue = Catalogue::new(vec![upstream()]);
        let (mut checked, mut misses) = (0, Vec::new());
        let mut names: Vec<_> =
            std::fs::read_dir(&corpus).expect("corpus goldens").map(|e| e.expect("entry").path()).collect();
        names.sort();
        for dir in names {
            let Ok(text) = std::fs::read_to_string(dir.join("caps.json")) else { continue };
            let caps: Value = serde_json::from_str(&text).expect("caps.json");
            let Some(fields) = caps["schema"]["fields"].as_array() else { continue };
            let file = crate::corpus::source_path(caps["file"].as_str().expect("file"));
            let def: Arc<Summary> = catalogue.describe(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let sha1 = dredgr_engine::sha1::sha1(&std::fs::read(&def.path).expect("read"));
            assert_eq!(
                caps["sha1"],
                sha1.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                "{}: vendor/ is not the file the corpus run recorded",
                def.id
            );
            for f in fields {
                let Some(shown) = f["selectOptions"].as_array() else { continue };
                let Some(d) =
                    def.settings.iter().find(|d| d.name == f["name"].as_str().unwrap_or("") && d.kind == "select")
                else {
                    continue;
                };
                checked += 1;
                let order = prowlarr_order(&d.options)
                    .unwrap_or_else(|| panic!("{} {}: keys outside the model", def.id, d.name));
                let ours: Vec<&str> = order.iter().map(|&i| d.options[i].1.as_str()).collect();
                let theirs: Vec<&str> = shown.iter().map(|o| o["name"].as_str().unwrap_or("")).collect();
                let places: Vec<u64> = shown.iter().map(|o| o["value"].as_u64().unwrap_or(u64::MAX)).collect();
                if ours != theirs || places != (0..shown.len() as u64).collect::<Vec<_>>() {
                    misses.push(format!(
                        "{} {}: keys {:?}, Prowlarr {theirs:?}, ours {ours:?}",
                        def.id,
                        d.name,
                        d.options.iter().map(|o| &o.0).collect::<Vec<_>>()
                    ));
                }
            }
        }
        assert!(misses.is_empty(), "{} of {checked} selects in another order:\n{}", misses.len(), misses.join("\n"));
        assert_eq!(checked, 912, "the recorded selects");
    }
}

/// The recorded backup through `dredgr import`'s own code
/// (`import::apply::command`) into a new data directory: the store then holds exactly the plan
/// (every row with Prowlarr's id), the report names everything the plan noted, Prowlarr's API key
/// is the one a start without `api_key` takes, and a second import is refused.
#[cfg(test)]
mod apply_replay {
    use dredgr_server::config::ServiceConfig;
    use dredgr_server::import::apply;
    use dredgr_server::store::{self, Store};

    use super::plan_replay::planned;
    use crate::rig;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    #[test]
    fn the_backup_imported_by_the_command() {
        let (b, _api, plan, _catalogue) = planned();
        let now = b.history.iter().map(|e| e.at).max().expect("history") + 60;
        let dir = std::env::temp_dir().join(format!("dredgr-import-apply-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let config_file = dir.join("dredgr.json");
        let data = dir.join("data");
        let defs = super::plan_replay::upstream();
        std::fs::write(
            &config_file,
            serde_json::json!({"data_dir": data, "definitions_url": "", "definitions": [defs]}).to_string(),
        )
        .expect("config");
        let config = ServiceConfig::load(&config_file).expect("a config file without api_key loads");
        let version = rig::pin("PROWLARR_VERSION");
        let zip = rig::root().join(format!("verify/golden/prowlarr-{version}/import/backup.zip"));
        let rt = rt();
        let report = rt.block_on(apply::command(&config, &zip, now)).expect("imported");

        // The report: the counts, then every note of the plan by its subject.
        let first = format!("Imported: {} indexer(s), {} app(s)", plan.indexers.len(), plan.apps.len());
        assert!(report.starts_with(&first), "{report}");
        for n in &plan.notes {
            assert!(report.contains(&format!("  {}: {}\n", n.subject, n.why)), "the report lacks {n:?}");
        }
        assert!(!report.contains(plan.api_key.as_deref().expect("Prowlarr's key")), "the report shows the API key");

        let st = Store::open(&data).expect("open");
        let apps = plan.apps.clone();
        let read = rt
            .block_on(st.call(move |c| {
                let entries = apps
                    .iter()
                    .map(|a| Ok((a.id, store::apps::entries(c, a.id)?)))
                    .collect::<store::rusqlite::Result<Vec<_>>>()?;
                Ok((
                    store::indexers::load(c)?,
                    store::apps::apps(c)?,
                    store::tags::list(c)?,
                    store::apps::profiles(c)?,
                    entries,
                    store::uses::load(c, now)?,
                    store::settings::load(c)?,
                    store::settings::api_key(c)?,
                    (store::proxies::load(c)?, store::webhooks::all(c)?),
                ))
            }))
            .expect("read back");
        let (indexers, apps, tags, profiles, entries, uses, settings, key, (proxies, webhooks)) = read;
        assert!(!plan.webhooks.is_empty());
        assert_eq!(webhooks, plan.webhooks);
        assert_eq!(indexers, plan.indexers);
        assert!(!plan.proxies.is_empty());
        assert_eq!(proxies, plan.proxies);
        for secret in ["proxypass1", "globalpass1"] {
            assert!(!report.contains(secret), "the report shows a proxy's password");
        }
        assert_eq!(apps, plan.apps);
        assert_eq!(tags.iter().map(|t| (t.id, t.label.clone())).collect::<Vec<_>>(), plan.tags);
        let mut want_profiles = plan.profiles.clone();
        if !want_profiles.iter().any(|p| p.id == 1) {
            want_profiles.insert(0, profiles[0].clone());
        }
        assert_eq!(
            profiles.iter().map(|p| (p.id, p.name.clone(), p.profile)).collect::<Vec<_>>(),
            want_profiles.iter().map(|p| (p.id, p.name.clone(), p.profile)).collect::<Vec<_>>()
        );
        for p in &profiles {
            let holders: Vec<u32> = plan.indexers.iter().filter(|i| i.sync_profile == p.id).map(|i| i.id).collect();
            assert_eq!(p.indexers, holders, "profile {}", p.id);
        }
        assert_eq!(entries, plan.entries);
        let mut counted: Vec<(u32, dredgr_server::limits::Use, i64)> = Vec::new();
        for (id, u) in &uses {
            counted.extend(u.queries.iter().map(|&at| (*id, dredgr_server::limits::Use::Query, at)));
            counted.extend(u.grabs.iter().map(|&at| (*id, dredgr_server::limits::Use::Grab, at)));
        }
        counted.sort_by_key(|u| (u.2, u.0, u.1 == dredgr_server::limits::Use::Grab));
        let mut want_uses = plan.uses.clone();
        want_uses.sort_by_key(|u| (u.2, u.0, u.1 == dredgr_server::limits::Use::Grab));
        assert!(!want_uses.is_empty(), "the recorded history counts uses");
        assert_eq!(counted, want_uses);
        let mut want_settings: Vec<(String, String)> =
            plan.settings.iter().map(|(n, v)| (n.key().to_string(), v.clone())).collect();
        want_settings.sort();
        assert_eq!(settings, want_settings);
        assert_eq!(
            dredgr_server::settings::api_key(config.api_key.as_deref(), key.clone()).ok(),
            plan.api_key,
            "a start without api_key in the file takes Prowlarr's"
        );
        assert_eq!(
            dredgr_server::settings::api_key(Some("mine"), key).ok().as_deref(),
            Some("mine"),
            "the file's api_key wins"
        );
        assert!(dredgr_server::settings::Settings::resolve(&config.settings(), &settings).is_ok());
        rt.block_on(st.close());

        let again = rt.block_on(apply::command(&config, &zip, now)).expect_err("a second import");
        assert!(again.contains("dredgr already holds indexers "), "{again}");
        std::fs::write(&config_file, serde_json::json!({"data_dir": dir.join("other"), "indexers": [{"id": 1, "name": "x", "base_url": "http://x/", "torznab": {}}]}).to_string()).expect("config");
        let listing = ServiceConfig::load(&config_file).expect("config");
        assert!(
            rt.block_on(apply::command(&listing, &zip, now))
                .expect_err("indexers listed")
                .starts_with("the config file lists indexers")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The recorded backup posted to `POST /dredgr/v1/import` of a dredgr in process
/// with the upstream definitions: the answer is the plan's, the store holds the plan, and the
/// running service serves every planned indexer (the definitions among them compiled and ready)
/// with the uses the plan counts; a second post is refused.
#[cfg(test)]
mod api_replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::Value;

    use super::plan_replay::{planned, upstream};
    use crate::rig;

    async fn post(state: &Arc<State>, body: Bytes) -> (u16, Value) {
        let req = hyper::Request::builder()
            .method("POST")
            .uri("/dredgr/v1/import")
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k")
            .header("Content-Type", "application/zip")
            .body(Full::new(body))
            .expect("request");
        let answer = api::handle(Arc::clone(state), req).await;
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).expect("JSON"))
    }

    #[tokio::test]
    async fn the_backup_imported_through_the_api() {
        let (b, _api, plan, _catalogue) = planned();
        let now = b.history.iter().map(|e| e.at).max().expect("history") + 60;
        let dir = std::env::temp_dir().join(format!("dredgr-import-api-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            catalogue: Arc::new(dredgr_server::catalogue::Catalogue::new(vec![upstream()])),
            data_dir: dir.clone(),
            ..System::default()
        };
        system.clock.set(now);
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(5).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
        let version = rig::pin("PROWLARR_VERSION");
        let zip = Bytes::from(
            std::fs::read(rig::root().join(format!("verify/golden/prowlarr-{version}/import/backup.zip")))
                .expect("backup"),
        );
        let (status, report) = post(&state, zip.clone()).await;
        assert_eq!(status, 200, "{report}");

        let entries: usize = plan.entries.iter().map(|(_, e)| e.len()).sum();
        assert_eq!(
            (
                report["indexers"].as_u64(),
                report["apps"].as_u64(),
                report["appEntries"].as_u64(),
                report["uses"].as_u64()
            ),
            (
                Some(plan.indexers.len() as u64),
                Some(plan.apps.len() as u64),
                Some(entries as u64),
                Some(plan.uses.len() as u64)
            )
        );
        let notes: Vec<(String, String)> = report["notes"]
            .as_array()
            .expect("notes")
            .iter()
            .map(|n| (n["subject"].as_str().unwrap_or("").to_string(), n["why"].as_str().unwrap_or("").to_string()))
            .collect();
        let want: Vec<(String, String)> = plan.notes.iter().map(|n| (n.subject.clone(), n.why.clone())).collect();
        assert_eq!(notes[..want.len()], want[..]);
        assert_eq!(notes[want.len()..].iter().map(|n| n.0.as_str()).collect::<Vec<_>>(), ["API key"]);

        let stored = store.call(|c| dredgr_server::store::indexers::load(c)).await.expect("load");
        assert_eq!(stored, plan.indexers);
        let served: Vec<Arc<dredgr_server::indexer::Indexer>> = state.config.with(|c| {
            let mut v: Vec<_> = c.indexers.values().cloned().collect();
            v.sort_by_key(|ix| ix.id);
            v
        });
        assert_eq!(served.iter().map(|ix| ix.cfg.clone()).collect::<Vec<_>>(), plan.indexers);
        assert!(served.iter().any(|ix| !ix.is_generic()), "the recorded backup holds definition indexers dredgr has");
        for ix in served.iter().filter(|ix| !ix.is_generic()) {
            assert!(ix.ready().await.is_ok(), "indexer {} ({}) compiles", ix.id, ix.name);
        }
        let mut counted: Vec<(u32, dredgr_server::limits::Use, i64)> = Vec::new();
        for ix in &served {
            let u = ix.uses();
            counted.extend(u.queries.iter().map(|&at| (ix.id, dredgr_server::limits::Use::Query, at)));
            counted.extend(u.grabs.iter().map(|&at| (ix.id, dredgr_server::limits::Use::Grab, at)));
        }
        let key = |u: &(u32, dredgr_server::limits::Use, i64)| (u.2, u.0, u.1 == dredgr_server::limits::Use::Grab);
        counted.sort_by_key(key);
        let mut want_uses = plan.uses.clone();
        want_uses.sort_by_key(key);
        assert_eq!(counted, want_uses);

        let (status, again) = post(&state, zip).await;
        assert_eq!(status, 409, "{again}");
        assert_eq!(state.config.with(|c| c.indexers.len()), plan.indexers.len());
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
