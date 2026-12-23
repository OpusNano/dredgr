//! `cargo xt compare daywords` (stepped clock): which day the pinned Prowlarr counts `today`,
//! `yesterday` and `tomorrow` from, and which day it gives a time without a date, with a zone after
//! the time and without one, asked at noon, ten minutes after local midnight (while the UTC date
//! is still the day before), once the UTC date has changed too, and in the evening (when it is
//! the next day at +08:00). The rig's zone must be east of UTC, by less than two hours and ten
//! minutes.
//!
//! Written to `verify/golden/<prowlarr>/daywords/daywords.json` and replayed by this module's
//! test. Nothing leaves loopback; the run happens inside the rig namespace.

use serde_json::{Value, json};

use crate::compare::{api, feed_items, install_defs, local_offset, mock, upstream};
use crate::rig;

const DEFINITION: &str = "dredgrprobedaywords";
const SITE: &str = "cmpdaywords";

/// The rows of the page: the definition's field that reads the text, and the text.
const ROWS: &[(&str, &str)] = &[
    ("fz", "today"),
    ("fz", "yesterday"),
    ("fz", "Tomorrow"),
    ("fz", "Today 00:05"),
    ("fz", "Today 22:30"),
    ("fz", "Yesterday 22:30"),
    ("fz", "Tomorrow 08:05"),
    ("fz", "Today 22:30 +08:00"),
    ("fz", "today 08:05 -07:00"),
    ("fz", "Yesterday 22:30 +01:00"),
    ("fz", "Today 2026-07-15T22:30:05.000000Z"),
    ("fz", "22:30"),
    ("dt", "today"),
    ("dt", "yesterday"),
    ("dt", "Tomorrow"),
    ("dt", "Today 00:05"),
    ("dt", "Today 22:30"),
    ("dt", "Yesterday 22:30"),
    ("dt", "Today 22:30+08:00"),
    ("dt", "Yesterday 22:30 +01:00"),
    ("dt", "22:30"),
    ("tp", "00:05"),
    ("tp", "22:30"),
    ("dp", "00:05"),
    ("dp", "22:30"),
    ("tz", "22:30 +08:00"),
    ("tz", "00:05 -07:00"),
    ("fz", "Today 02:10 +08:00"),
    ("dt", "Today 02:10 +08:00"),
    ("dt", "Yesterday 22:30 -07:00"),
    ("tz", "02:10 +08:00"),
];

/// When the page is searched: a label, days after the recording's first day, local seconds into it.
const MOMENTS: &[(&str, i64, i64)] = &[
    ("noon", 0, 12 * 3600 + 1800),
    ("after local midnight", 1, 600),
    ("after UTC midnight", 1, 2 * 3600 + 600),
    ("evening", 1, 19 * 3600 + 1080),
];

const LEAD_S: i64 = 120;

fn page() -> String {
    let rows: Vec<Value> = ROWS
        .iter()
        .enumerate()
        .map(|(i, (field, text))| json!({"id": i + 1, "name": format!("{field} {text}"), (*field): text}))
        .collect();
    json!({ "data": rows }).to_string()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let page = page();
    let config = json!({"kind": "json", "total": 0, "routes": [{"path": "api/daywords", "content_type": "application/json", "body": page}]});
    let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&config.to_string()));
    assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    let url = format!("http://127.0.7.1:{}/site/{SITE}/", rig::MOCK_PORT);

    let data = rig::run_dir().join("prowlarr-daywords");
    let _ = std::fs::remove_dir_all(&data);
    install_defs(&data, &[DEFINITION], &[(DEFINITION, &url)]);
    let clock = rig::Clock::new(&data);
    let prowlarr = rig::start_prowlarr_for_cases_clocked(&data, Some(&clock));
    eprintln!("Prowlarr {} is up on the stepped clock", prowlarr.version);

    let schema = api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json();
    let schema = schema.as_array().expect("schema array");
    let mut item = schema.iter().find(|s| s["definitionName"] == DEFINITION).expect("Prowlarr loads the probe").clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["name"] = json!(SITE);
    crate::compare_sync::set_field(&mut item, "baseUrl", json!(url));
    let r = api(&prowlarr.key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding the indexer: {:.600}", r.body);
    let id = r.json()["id"].as_u64().expect("indexer id");

    let now = clock.now();
    let mut day0 = (now + local_offset(now)).div_euclid(86_400);
    let at = |day: i64, local_s: i64| {
        let wall = day * 86_400 + local_s;
        wall - local_offset(wall - local_offset(wall))
    };
    if at(day0, MOMENTS[0].2) < now + LEAD_S {
        day0 += 1;
    }

    let mut moments = Vec::new();
    for &(label, day, local_s) in MOMENTS {
        let t = at(day0 + day, local_s);
        clock.advance_to(t);
        mock("DELETE", "/__mock/log", None);
        let feed = rig::prowlarr_url(&format!("/{id}/api?t=search&extended=1&apikey={}", prowlarr.key));
        let reply = crate::http::get(&feed, 120).expect("Prowlarr's feed");
        let now = clock.now();
        assert_eq!(reply.status, 200, "{label}: {:.600}", reply.body);
        assert_eq!(upstream(SITE).len(), 1, "{label}: Prowlarr asked the site once");
        let dates: Vec<Value> =
            feed_items(&reply.body).iter().map(|i| json!([i.get("title"), i.get("pubDate")])).collect();
        println!("--- {label}: {now}, {} s into the local day", (now + local_offset(now)).rem_euclid(86_400));
        for d in &dates {
            println!("  {:<42} {}", d[0].as_str().unwrap_or("-"), d[1].as_str().unwrap_or("-"));
        }
        moments.push(json!({"moment": label, "now": now, "utc_offset_s": local_offset(now), "dates": dates}));
    }

    let dir = rig::root().join(format!("verify/golden/prowlarr-{}/daywords", prowlarr.version));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let doc =
        json!({"prowlarr": prowlarr.version, "definition": DEFINITION, "url": url, "page": page, "moments": moments});
    std::fs::write(dir.join("daywords.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod replay {
    use dredgr_engine::date::{Clock, Timestamp};
    use dredgr_engine::login::Session;
    use dredgr_engine::search::{CompiledDefinition, Config, Response, run_blocking};

    use super::*;
    use crate::compare::{
        CentralEurope, Item, day_shifts, definition_text, diff_items, diff_items_day_words, dredgr_items,
        holds_day_word, query_from, stated_offsets,
    };

    /// dredgr's dates are Prowlarr's, but for the day: after a day word Prowlarr puts the time,
    /// turned into local time of day, on the day counted from the UTC day, and it counts a time
    /// without a date from the local day; dredgr counts both from the day in the zone the text
    /// states, else from the local day.
    #[test]
    fn dates_as_prowlarr_but_for_the_day_they_count_from() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/daywords/daywords.json"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let g: Value = serde_json::from_str(&text).expect("golden json");
        let page = g["page"].as_str().expect("page");
        let compiled = CompiledDefinition::compile(&definition_text(DEFINITION)).expect("compiles");
        let config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
        let moments = g["moments"].as_array().expect("moments");
        assert_eq!(moments.len(), MOMENTS.len());
        let mut apart = std::collections::BTreeSet::new();
        for m in moments {
            let clock = Clock { now: Timestamp(m["now"].as_i64().expect("now")), zone: &CentralEurope };
            let (mut session, query) = (Session::new(), query_from(&[("t", "search")]));
            let search = compiled.search(&config, &mut session, &query, clock);
            let headers = vec![("content-type".to_string(), "application/json".to_string())];
            let outcome =
                run_blocking(search, |_| Response { status: 200, headers: headers.clone(), body: page.into() })
                    .expect("dredgr reads the page");
            let ours = dredgr_items(&outcome.releases, SITE, 1, compiled.definition.privacy, &CentralEurope);
            let theirs = m["dates"].as_array().expect("dates");
            assert_eq!((ours.len(), theirs.len()), (ROWS.len(), ROWS.len()), "{}", m["moment"]);
            let day = |offset: i64| (clock.now.0 + offset).div_euclid(86_400);
            let local_offset = m["utc_offset_s"].as_i64().expect("offset");
            let allowed = day_shifts(&clock, &compiled.definition, [page.as_bytes()]);
            for (ours, theirs) in ours.iter().zip(theirs) {
                let title = theirs[0].as_str().expect("title");
                let dated = |date: &str| {
                    Item::from([("title".into(), title.to_string()), ("pubDate".into(), date.to_string())])
                };
                let (p, d) = (dated(theirs[1].as_str().expect("date")), dated(&ours["pubDate"]));
                assert_eq!(ours["title"], title);
                let stated = stated_offsets(title.as_bytes()).first().copied();
                let (word, zoned) = (holds_day_word(title.as_bytes()), stated.is_some());
                let offset = stated.unwrap_or(local_offset);
                let shift = if word {
                    day(offset) - day(0) + (time_of_day(title) - offset + local_offset).div_euclid(86_400)
                } else {
                    day(offset) - day(local_offset)
                };
                let label = format!("{}: {title}: {shift} days: {p:?} {d:?}", m["moment"]);
                assert_eq!(diff_items(&p, &d, &clock, 0).is_empty(), shift == 0, "{label}");
                assert!(diff_items_day_words(&p, &d, &clock, 0, &[shift]).is_empty(), "{label}");
                assert!(shift == 0 || allowed.contains(&shift), "{label}: {allowed:?}");
                if shift != 0 {
                    apart.insert((word, zoned, shift));
                }
            }
        }
        let expected = [(false, true, -1), (false, true, 1), (true, false, 1), (true, true, -1), (true, true, 1)];
        assert_eq!(apart.into_iter().collect::<Vec<_>>(), expected, "(day word, zone, days) seen apart");
    }

    /// Seconds into the day of the `HH:mm` in `text`; 0 without one.
    fn time_of_day(text: &str) -> i64 {
        let Some(i) = text.find(':') else { return 0 };
        let two = |s: &str| s.parse::<i64>().expect("two digits");
        two(&text[i - 2..i]) * 3600 + two(&text[i + 1..i + 3]) * 60
    }

    #[test]
    fn a_copied_date_may_differ_by_the_days_and_nothing_else() {
        let clock = Clock { now: Timestamp(1_794_680_280), zone: &CentralEurope };
        let item = |text: &str| {
            let date = "Sat, 14 Nov 2026 19:00:00 +0100";
            Item::from([("description".into(), text.to_string()), ("pubDate".into(), date.to_string())])
        };
        let same = |p: &str, d: &str| diff_items_day_words(&item(p), &item(d), &clock, 5, &[1]).is_empty();
        let prowlarr = "z=Sat, 14 Nov 2026 15:30:00 +1|p=x";
        assert!(same(prowlarr, "z=Sun, 15 Nov 2026 15:30:00 +1|p=x"));
        assert!(!same(prowlarr, "z=Mon, 16 Nov 2026 15:30:00 +1|p=x"), "two days");
        assert!(!same(prowlarr, "z=Sun, 15 Nov 2026 16:30:00 +1|p=x"), "another time");
        assert!(!same(prowlarr, "z=Sun, 15 Nov 2026 15:30:00 +1|p=y"), "another text");
    }

    #[test]
    fn a_day_apart_is_allowed_only_for_texts_that_can_differ() {
        let compiled = CompiledDefinition::compile(&definition_text("dredgrbenchjson")).expect("compiles");
        // 14 November 2026, 19:18 at +01:00.
        let clock = Clock { now: Timestamp(1_794_680_280), zone: &CentralEurope };
        let shifts = |page: &str| day_shifts(&clock, &compiled.definition, [page.as_bytes()]);
        assert_eq!(shifts(r#"{"date": "Today 02:10 +08:00"}"#), [1]);
        assert_eq!(shifts(r#"{"date": "Today 02:10"}"#), [0; 0]);
        assert_eq!(shifts(r#"{"date": "2026-11-15 02:10:00 +08:00"}"#), [0; 0]);
        assert_eq!(
            stated_offsets(b"2026-11-15 02:10:00+0800, 1234-0800, \" -07:30\", 10:00 +99:00"),
            [28_800, -27_000]
        );
    }
}
