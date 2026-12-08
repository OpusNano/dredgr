use super::*;

use serde_json::Value;

/// Every check dredgr has, from the API's document (its `HealthCheck` enum).
fn every_check() -> Vec<HealthCheck> {
    let doc = crate::native::document("");
    let words = doc["components"]["schemas"]["HealthCheck"]["enum"].as_array().cloned().expect("HealthCheck's values");
    words.into_iter().map(|w| serde_json::from_value(w).expect("a check")).collect()
}

fn level_of(word: &str) -> HealthLevel {
    serde_json::from_value(json!(word)).expect("a level")
}

/// Prowlarr's webhook events replayed (golden `webhook/webhook.json`, `cargo xt compare
/// webhook`). Each step after the start-up grace is played as the issues Prowlarr's checks
/// found at its end, each of Prowlarr's checks as dredgr's that finds the same (`source`), with
/// Prowlarr's message; and before them the state an event of the step shows, where the end
/// differs (Prowlarr's checks ran more than once in the step: an indexer failing, then every
/// one). What `Seen::changes` makes of them, filtered as each receiver was set up, is what
/// Prowlarr sent each, body for body but `instanceName` (dredgr's) and `wikiUrl` (Prowlarr's
/// wiki; dredgr sends none).
#[test]
fn prowlarr_events_replayed() {
    let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
    let version = pins.lines().find_map(|l| l.strip_prefix("PROWLARR_VERSION=")).expect("pin").trim_matches('"');
    let path = format!("{}/../../verify/golden/prowlarr-{version}/webhook/webhook.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).expect("json");
    let checks = every_check();
    let check_of = |source: &str| checks.iter().copied().find(|c| super::source(*c) == source);
    // The receivers as the recorder sets them up: every event, and errors only.
    let hook = |warnings: bool| Webhook {
        id: 0,
        name: String::new(),
        url: String::new(),
        put: false,
        username: String::new(),
        password: String::new(),
        on_health_issue: true,
        include_health_warnings: warnings,
        on_health_restored: true,
        on_grab: false,
        tags: Vec::new(),
    };
    let receivers = [("hookall", hook(true)), ("hookerr", hook(false))];
    let as_dredgr = |mut body: Value| {
        let o = body.as_object_mut().expect("a body");
        o.remove("wikiUrl");
        o.insert("instanceName".into(), json!(INSTANCE));
        body
    };
    let issue = |check: HealthCheck, level: HealthLevel, message: &str| HealthIssue {
        check,
        level,
        message: message.into(),
        indexers: Vec::new(),
        definitions: Vec::new(),
        apps: Vec::new(),
        proxies: Vec::new(),
        webhooks: Vec::new(),
    };

    let mut seen = Seen::default();
    let mut grace = true;
    let (mut replayed, mut events) = (0, 0);
    for step in g["steps"].as_array().expect("steps") {
        let label = step["step"].as_str().expect("label");
        let got = &step["got"];
        let sent = |r: &str| -> Vec<Value> {
            got[r].as_array().expect("a receiver's log").iter().map(|e| e["body"].clone()).collect()
        };
        if label.starts_with("add ") || label.starts_with("test ") {
            for (r, _) in &receivers {
                assert!(sent(r).iter().all(|b| b["eventType"] == "Test"), "{label}: {r}");
            }
            assert_eq!(
                sent("hookdown").len(),
                usize::from(label == "add hookdown") * 2,
                "{label}: a receiver answering 500 is never saved, its test sent per try"
            );
            continue;
        }
        let Some(health) = step["extra"]["health"].as_array() else { continue };
        if label.starts_with("20 min on") {
            grace = false;
        }
        if grace {
            assert!(receivers.iter().all(|(r, _)| sent(r).is_empty()), "{label}: nothing in Prowlarr's grace");
            continue;
        }
        let end: Vec<HealthIssue> = health
            .iter()
            .map(|h| {
                let source = h["source"].as_str().expect("source");
                let check = check_of(source)
                    .unwrap_or_else(|| panic!("{label}: Prowlarr's {source} has no counterpart in dredgr"));
                issue(check, level_of(h["type"].as_str().expect("type")), h["message"].as_str().expect("message"))
            })
            .collect();
        let mut states = Vec::new();
        for body in sent("hookall").iter().filter(|b| b["eventType"] == "Health") {
            let check = check_of(body["type"].as_str().expect("type")).expect("a check dredgr has");
            let i = issue(
                check,
                level_of(body["level"].as_str().expect("level")),
                body["message"].as_str().expect("message"),
            );
            if !end.contains(&i) {
                let mut before: Vec<HealthIssue> = states.last().cloned().unwrap_or_else(|| {
                    seen.issues.clone().unwrap_or_default().into_iter().map(|(c, l, m)| issue(c, l, &m)).collect()
                });
                before.retain(|b| b.check != check);
                before.push(i);
                states.push(before);
            }
        }
        states.push(end);
        let mut made = Vec::new();
        for state in &states {
            made.extend(seen.changes(state));
        }
        for (r, w) in &receivers {
            let mut want: Vec<String> = sent(r).into_iter().map(|b| as_dredgr(b).to_string()).collect();
            let mut have: Vec<String> = made.iter().filter(|e| e.wanted_by(w)).map(|e| e.body().to_string()).collect();
            want.sort();
            have.sort();
            events += want.len();
            assert_eq!(have, want, "{label}: {r}");
        }
        assert!(sent("hookdown").is_empty(), "{label}");
        replayed += 1;
    }
    assert!(replayed >= 10 && events >= 8, "the recording exercises the rule: {replayed} steps, {events} events");
}

/// What the replay above cannot show: notices are never sent, and a webhook that wants only
/// one of the two events gets only that one.
#[test]
fn levels_and_kinds_wanted() {
    let w = |issue: bool, restored: bool, warnings: bool| Webhook {
        id: 1,
        name: "w".into(),
        url: "http://h/".into(),
        put: false,
        username: String::new(),
        password: String::new(),
        on_health_issue: issue,
        include_health_warnings: warnings,
        on_health_restored: restored,
        on_grab: false,
        tags: Vec::new(),
    };
    let e = |restored: bool, level: HealthLevel| Event {
        restored,
        check: HealthCheck::DefinitionsRefused,
        level,
        message: "m".into(),
    };
    assert!(!e(false, HealthLevel::Notice).wanted_by(&w(true, true, true)));
    assert!(e(false, HealthLevel::Error).wanted_by(&w(true, false, false)));
    assert!(!e(true, HealthLevel::Error).wanted_by(&w(true, false, false)));
    assert!(e(true, HealthLevel::Error).wanted_by(&w(false, true, false)));
    assert!(!e(true, HealthLevel::Warning).wanted_by(&w(false, true, false)));
    assert!(e(true, HealthLevel::Warning).wanted_by(&w(false, true, true)));
    let all = every_check();
    let mut names: Vec<&str> = all.iter().map(|c| source(*c)).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len(), "every check has a `type` of its own");
}

/// Prowlarr's grab events replayed (golden `webhook/grab.json`, `cargo xt compare
/// webhookgrab`). Each grab is played as dredgr's [`Grab`]: the indexer the site's request (or
/// the redirect) names, with its tags as the recorder set them; the title its feed gave the
/// link; the source by [`grab_source`] from the grab's `User-Agent`; the host of `127.0.0.1`.
/// What each receiver, set up as the recorder did, is sent is what Prowlarr sent it, body for
/// body but `instanceName`. Two steps differ, declared: a grab with `X-Prowlarr-Client` (Prowlarr's
/// own UI: `manual`, to the webhooks including manual grabs; dredgr has no UI of its own, so
/// every grab is `api`) and a link without its title (Prowlarr refuses the link; dredgr serves it,
/// its title empty).
#[test]
fn prowlarr_grabs_replayed() {
    let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
    let version = pins.lines().find_map(|l| l.strip_prefix("PROWLARR_VERSION=")).expect("pin").trim_matches('"');
    let path = format!("{}/../../verify/golden/prowlarr-{version}/webhook/grab.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).expect("json");
    let tag = g["tag"].as_u64().expect("tag") as u32;
    let hook = |on_grab: bool, tags: Vec<u32>| Webhook {
        id: 0,
        name: String::new(),
        url: String::new(),
        put: false,
        username: String::new(),
        password: String::new(),
        on_health_issue: false,
        include_health_warnings: false,
        on_health_restored: false,
        on_grab,
        tags,
    };
    let receivers = [
        ("hgall", hook(true, vec![])),
        ("hgapi", hook(true, vec![])),
        ("hgtag", hook(true, vec![tag])),
        ("hghealth", hook(false, vec![])),
        ("hgdown", hook(true, vec![])),
    ];
    let steps = g["steps"].as_array().expect("steps");
    let feeds =
        steps.iter().find(|s| s["step"] == "searched").expect("the feeds")["extra"]["feeds"].as_array().expect("feeds");
    let titles_of = |site: &str| {
        feeds
            .iter()
            .find(|f| f["site"] == site)
            .and_then(|f| f["titles"].as_array())
            .unwrap_or_else(|| panic!("{site}'s feed"))
    };
    // The host of 127.0.0.1 is the system's name for it: `localhost` where Prowlarr was recorded
    // (Linux), and on macOS; Windows names the computer (`ping -a 127.0.0.1`), as Prowlarr there
    // does through the same resolver. The bodies take the recorded name; `host` is checked
    // against it where the system names it so, and on Windows to give a name, not the address.
    let localhost = "localhost";
    #[cfg(unix)]
    assert_eq!(host(std::net::IpAddr::from([127, 0, 0, 1])), localhost);
    #[cfg(windows)]
    {
        // Winsock starts with the first socket (in dredgr, the listener's).
        let _socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
        let name = host(std::net::IpAddr::from([127, 0, 0, 1]));
        assert!(!name.is_empty() && name.parse::<std::net::IpAddr>().is_err(), "{name}");
    }
    let (mut replayed, mut sent) = (0, 0);
    for step in steps {
        let label = step["step"].as_str().expect("label");
        let Some(grab) = step["extra"].get("grab") else { continue };
        let got = |r: &str| -> Vec<Value> {
            step["got"][r].as_array().expect("receiver").iter().map(|e| e["body"].clone()).collect()
        };
        match label {
            "file, Prowlarr's UI" => {
                assert_eq!(got("hgall")[0]["trigger"], "manual", "Prowlarr's own grab, as declared");
                assert!(got("hgapi").is_empty());
                continue;
            }
            "file, no title" => {
                assert_eq!(grab["status"], 500, "Prowlarr refuses the link, as declared");
                assert!(receivers.iter().all(|(r, _)| got(r).is_empty()));
                continue;
            }
            _ => {}
        }
        // `/site/<site>/dl/<n>.torrent` (or `download/<n>.torrent`), asked or redirected to.
        let target = step["site"]
            .as_array()
            .and_then(|s| s.first())
            .and_then(|s| s["uri"].as_str())
            .or_else(|| grab["location"].as_str())
            .expect("where the grab went");
        let rest = &target[target.find("/site/").expect("a site path") + 6..];
        let (site, file) = rest.split_once('/').expect("site and file");
        let n: usize = file
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".torrent"))
            .and_then(|f| f.parse().ok())
            .expect("release number");
        let agent = step["extra"]["headers"]
            .as_array()
            .and_then(|h| h.iter().find(|h| h[0] == "User-Agent"))
            .and_then(|h| h[1].as_str());
        let event = Grab {
            indexer: 0,
            indexer_name: site.to_string(),
            indexer_tags: if site == "hgtztag" { vec![tag] } else { vec![] },
            title: titles_of(site)[n - 1].as_str().expect("title").to_string(),
            source: grab_source(agent),
            peer: None,
        };
        let mut body = event.body(localhost);
        body["instanceName"] = json!("Prowlarr");
        for (r, w) in &receivers {
            let want: Vec<Value> = if event.wanted_by(w) { vec![body.clone()] } else { vec![] };
            assert_eq!(got(r), want, "{label}: {r}");
            sent += want.len();
        }
        replayed += 1;
    }
    assert!(replayed >= 10 && sent >= 30, "the recording exercises the rule: {replayed} grabs, {sent} events");
}

/// Prowlarr's `source` rule beyond the recorded agents (`UserAgentParser`): a name of letters
/// and digits, alone or followed by `/` and more; a browser and anything else are `Other`.
#[test]
fn grab_sources_by_prowlarrs_rule() {
    for (agent, source) in [
        (Some("Sonarr/4.0.9.2244 (ubuntu 22.04)"), "Sonarr"),
        (Some("  Radarr/5.14  "), "Radarr"),
        (Some("curl"), "curl"),
        (Some("Lidarr/2"), "Lidarr"),
        (Some("Mozilla/5.0 (X11) Firefox/131.0"), "Other"),
        (Some("Mozilla/4.0"), "Mozilla"),
        (Some("my agent/1"), "Other"),
        (Some("Sonarr/"), "Other"),
        (Some("nzb-get/21"), "Other"),
        (Some(""), "Other"),
        (None, "Other"),
    ] {
        assert_eq!(grab_source(agent), source, "{agent:?}");
    }
}
