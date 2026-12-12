//! dredgr's own API answers, pinned. A fixed list of requests per area is played in order against
//! an in-process server whose clock is held still, with three local Generic Torznab sites behind
//! it (`compare_api`'s); each answer's status, content type and body, made stable, is kept as a
//! digest in `verify/answers/<area>.tsv` ([`crate::feeds::Answers`]). A changed answer is a
//! changed line; `cargo xt feeds` rewrites the lists and their diff is reviewed with the commit.
//! `DREDGR_SHOW_ANSWERS=1` prints the answers as kept.

#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;

    use crate::feeds::Answers;

    /// Set (to anything) to print each answer as it is kept, to see what a changed line holds.
    const SHOW_VAR: &str = "DREDGR_SHOW_ANSWERS";

    /// The unix second the server's clock is held at.
    const NOW: i64 = 1_767_225_600;

    /// The requests, played in this order: (area, method, path, JSON body). `{site}` in a path
    /// or body is the local sites' address. Ids follow from the order: a fresh store numbers
    /// from 1, the default sync profile is 1.
    const REQUESTS: &[(&str, &str, &str, &str)] = &[
        ("settings", "GET", "/dredgr/v1/system/status", ""),
        ("settings", "GET", "/dredgr/v1/health", ""),
        ("settings", "GET", "/dredgr/v1/health/checks", ""),
        ("settings", "GET", "/dredgr/v1/settings", ""),
        ("settings", "PATCH", "/dredgr/v1/settings", r#"{"logLevel":"debug"}"#),
        ("settings", "PATCH", "/dredgr/v1/settings", r#"{"noSuchSetting":1}"#),
        ("settings", "GET", "/dredgr/v1/auth", ""),
        ("tags", "POST", "/dredgr/v1/tags", r#"{"label":"one"}"#),
        ("tags", "POST", "/dredgr/v1/tags", r#"{"label":""}"#),
        ("tags", "PUT", "/dredgr/v1/tags/1", r#"{"label":"uno"}"#),
        ("tags", "GET", "/dredgr/v1/tags", ""),
        ("tags", "GET", "/dredgr/v1/tags/9", ""),
        ("indexers", "GET", "/dredgr/v1/syncprofiles", ""),
        (
            "indexers",
            "POST",
            "/dredgr/v1/syncprofiles",
            r#"{"name":"Interactive","enableRss":false,"enableAutomaticSearch":false,"enableInteractiveSearch":true,"minimumSeeders":7}"#,
        ),
        (
            "indexers",
            "POST",
            "/dredgr/v1/indexers",
            r#"{"name":"apiok","kind":"torznab","baseUrl":"{site}/site/apiok"}"#,
        ),
        (
            "indexers",
            "POST",
            "/dredgr/v1/indexers",
            r#"{"name":"apifail","kind":"torznab","baseUrl":"{site}/site/apifail","tags":[1],"syncProfileId":2}"#,
        ),
        ("indexers", "POST", "/dredgr/v1/indexers", r#"{"name":"nothing"}"#),
        ("indexers", "GET", "/dredgr/v1/indexers", ""),
        ("indexers", "GET", "/dredgr/v1/indexers/2", ""),
        ("indexers", "GET", "/dredgr/v1/indexers/9", ""),
        ("indexers", "POST", "/dredgr/v1/indexers/1/test", ""),
        (
            "proxies",
            "POST",
            "/dredgr/v1/proxies?forceSave=true",
            r#"{"name":"One","kind":"http","host":"127.0.0.1","port":9,"tags":[1]}"#,
        ),
        ("proxies", "POST", "/dredgr/v1/proxies", r#"{"name":"Two","kind":"gopher","host":"127.0.0.1","port":9}"#),
        (
            "proxies",
            "PUT",
            "/dredgr/v1/proxies/1?forceSave=true",
            r#"{"name":"Uno","kind":"socks5","host":"127.0.0.1","port":9}"#,
        ),
        ("proxies", "GET", "/dredgr/v1/proxies", ""),
        (
            "apps",
            "POST",
            "/dredgr/v1/apps?forceSave=true",
            r#"{"name":"tv","kind":"sonarr","syncLevel":"disabled","baseUrl":"http://127.0.0.1:9","apiKey":"appkey","dredgrUrl":"http://127.0.0.1:9696"}"#,
        ),
        ("apps", "POST", "/dredgr/v1/apps", r#"{"name":"bad","kind":"nosuchapp"}"#),
        ("apps", "GET", "/dredgr/v1/apps", ""),
        ("apps", "GET", "/dredgr/v1/apps/1", ""),
        ("apps", "GET", "/dredgr/v1/sync/targets", ""),
        (
            "webhooks",
            "POST",
            "/dredgr/v1/webhooks?forceSave=true",
            r#"{"name":"grabs","url":"http://127.0.0.1:9/hook","onGrab":true}"#,
        ),
        ("webhooks", "POST", "/dredgr/v1/webhooks", r#"{"name":"bad","url":"not a url"}"#),
        (
            "webhooks",
            "PUT",
            "/dredgr/v1/webhooks/1?forceSave=true",
            r#"{"name":"all","url":"http://127.0.0.1:9/hook","method":"PUT"}"#,
        ),
        ("webhooks", "GET", "/dredgr/v1/webhooks", ""),
        ("torznab", "GET", "/1/api?t=caps&apikey=k", ""),
        ("torznab", "GET", "/1/api?t=search&q=show&apikey=k", ""),
        ("torznab", "GET", "/1/api?t=search&apikey=k", ""),
        ("torznab", "GET", "/2/api?t=search&q=show&apikey=k", ""),
        ("torznab", "GET", "/1/api?t=tvsearch&season=one&apikey=k", ""),
        ("torznab", "GET", "/1/api?t=search&q=show", ""),
        ("torznab", "GET", "/9/api?t=caps&apikey=k", ""),
        ("history", "GET", "/dredgr/v1/history", ""),
        ("history", "GET", "/dredgr/v1/stats", ""),
        ("prowlarr", "GET", "/api/v1/system/status?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/indexer?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/indexerstatus?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/indexerstats?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/appprofile?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/health?apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/search?query=show&apikey=k", ""),
        ("prowlarr", "GET", "/api/v1/indexer", ""),
        ("webhooks", "DELETE", "/dredgr/v1/webhooks/1", ""),
        ("apps", "DELETE", "/dredgr/v1/apps/1", ""),
        ("proxies", "DELETE", "/dredgr/v1/proxies/1", ""),
        ("indexers", "DELETE", "/dredgr/v1/indexers/2", ""),
        ("tags", "DELETE", "/dredgr/v1/tags/1", ""),
        ("indexers", "GET", "/dredgr/v1/indexers", ""),
    ];

    /// The JSON keys whose values differ from run to run or from machine to machine: the
    /// version, build and host, wall-clock times the held clock does not drive, and durations.
    const MASKED: &[&str] = &[
        "version",
        "os",
        "arch",
        "startTime",
        "uptimeSeconds",
        "buildTime",
        "isDebug",
        "isProduction",
        "startupPath",
        "osName",
        "osVersion",
        "runtimeVersion",
        "databaseVersion",
        "elapsedMs",
        "averageMs",
        "p95Ms",
        "averageResponseTime",
        "averageGrabResponseTime",
    ];

    /// `text` with the value of each [`MASKED`] key that is not null written as `"[masked]"`.
    fn masked(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find("\":") {
            let key_start = rest[..at].rfind('"').map_or(at, |q| q + 1);
            let (head, tail) = rest.split_at(at + 2);
            out.push_str(head);
            rest = tail;
            if !MASKED.contains(&&head[key_start..at]) || rest.starts_with("null") {
                continue;
            }
            let end = if let Some(string) = rest.strip_prefix('"') {
                let mut escaped = false;
                1 + string
                    .char_indices()
                    .find(|&(_, c)| {
                        let closes = c == '"' && !escaped;
                        escaped = c == '\\' && !escaped;
                        closes
                    })
                    .map_or(string.len(), |(i, _)| i + 1)
            } else {
                rest.find([',', '}', ']']).unwrap_or(rest.len())
            };
            out.push_str("\"[masked]\"");
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// The answer with what differs from run to run replaced: the sites' address (also inside
    /// the sealed download links of indexers 1 and 2, opened), the data folder and the
    /// [`MASKED`] values.
    fn stable(body: &[u8], site: &str, data: &str, key: &dredgr_server::links::LinkKey) -> Vec<u8> {
        let open = |text: String, id| crate::compare_native::replay::stable_body(&text, key, id, site, "{site}");
        let text = open(open(String::from_utf8_lossy(body).into_owned(), 1), 2);
        masked(&text.replace(site, "{site}").replace(data, "{data}")).into_bytes()
    }

    #[test]
    fn masking_keeps_nulls_and_other_keys() {
        let text = r#"{"version":"1.2\"3","os":null,"averageMs":12,"name":"version","p95Ms":4}"#;
        assert_eq!(
            masked(text),
            r#"{"version":"[masked]","os":null,"averageMs":"[masked]","name":"version","p95Ms":"[masked]"}"#
        );
    }

    #[tokio::test]
    async fn own_api_answers_match_the_lists() {
        let dir = std::env::temp_dir().join(format!("dredgr-answers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            limits: dredgr_server::transport::Limits { spacing: std::time::Duration::ZERO, ..Default::default() },
            ..System::default()
        };
        system.clock.set(NOW);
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
        let site = format!("http://{}", crate::compare_api::replay::serve_sites().await);
        let mut lists: std::collections::BTreeMap<&str, Answers> = Default::default();
        for (n, (area, method, path, body)) in REQUESTS.iter().enumerate() {
            let path = path.replace("{site}", &site);
            let mut req = hyper::Request::builder().method(*method).uri(&path).header("host", "localhost:9696");
            if path.starts_with("/dredgr/") {
                req = req.header("X-Api-Key", "k").header("content-type", "application/json");
            }
            let body = Bytes::from(body.replace("{site}", &site));
            let answer = api::handle(Arc::clone(&state), req.body(Full::new(body)).expect("request")).await;
            // A change to apps or indexers syncs the apps in a task of its own: the next answer
            // may show its outcome only once it has ended.
            let start = std::time::Instant::now();
            while dredgr_server::sync::run::pending(&state) {
                assert!(start.elapsed() < std::time::Duration::from_secs(30), "the apps' sync did not end");
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            let status = answer.status().as_u16();
            let ct = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let bytes = stable(
                &answer.into_body().collect().await.expect("body").to_bytes(),
                &site,
                &dir.to_string_lossy(),
                &state.links,
            );
            if std::env::var_os(SHOW_VAR).is_some() {
                eprintln!("== {n:02} {method} {path} {status} {ct}\n{}", String::from_utf8_lossy(&bytes));
            }
            let list = lists.entry(area).or_insert_with(|| Answers::api(area));
            list.add(&format!("{n:02} {method} {path}"), status, &ct, &bytes);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let differences: Vec<String> = lists.into_values().flat_map(|l| l.check(true)).collect();
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }
}
