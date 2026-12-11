//! MyAnonamouse: the model of its JSON search and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/MyAnonamouse.cs` speaks it: no login; the user's `mam_id` (a
//! setting) as a cookie on every request, a `mam_id` the site sets kept and sent in its place; a
//! search is `GET <base>tor/js/loadSearchJSONbasic.php?tor[text]=..&tor[searchType]=..&..`,
//! answered with `{"data": [..]}` read into Prowlarr's typed class (Newtonsoft); the user's class
//! asked at `jsonLoad.php` (VIP freeleech). A file is `tor/download.php?tid=<id>[&fl=1]`. No
//! account and no page of the site: the site's refusal of a stale `mam_id` (403), its `Set-Cookie`
//! on every search and the fields Prowlarr does not read are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "myanonamouse",
    implementation: "MyAnonamouse",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    /// The `mam_id` every group adds with, and the session cookie the site takes.
    const MAM_ID: &str = "dredgr-mam-fake-0000-0001";

    fn golden(phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native myanonamouse`"
        );
        doc
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn cookie(request: &Value) -> Option<&str> {
        request["headers"].as_array().expect("headers").iter().find(|h| h[0] == "cookie").and_then(|h| h[1].as_str())
    }

    /// The searches: brackets as written, the term's non-words one space, `tor[cat][]=0` for
    /// all; films, shows and music ask nothing; the user's class asked by the add's test and
    /// kept; the `mam_id` the site set sent from then on, the setting's by the test.
    #[test]
    fn myanonamouse_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let uri = |g: &str, case: &str| {
            step(&doc, g, "search", Some(case))["upstream"][0]["uri"].as_str().map(str::to_string)
        };
        assert!(uri("modes-a", "q-special").expect("asked").starts_with("/tor/js/loadSearchJSONbasic.php?tor[text]=Ender+s+Game+Part+2+x+co+1+quoted+a+b+c+100+y&tor[searchType]=all&"));
        assert!(uri("modes-a", "rss").expect("asked").ends_with("&thumbnails=1&description=1&tor[cat][]=0"));
        assert_eq!(uri("modes-a", "q-symbols"), None);
        assert_eq!(uri("modes-c", "movie-q"), None);
        assert!(uri("cats-b", "unmapped-mixed").expect("asked").ends_with("&tor[cat][0]=79"));
        let add = &step(&doc, "modes-b", "add", None)["upstream"];
        assert_eq!(add[1]["uri"], "/jsonLoad.php");
        assert_eq!(step(&doc, "modes-b", "search", Some("book-rss"))["upstream"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            cookie(&step(&doc, "cookie-rotated", "search", Some("after"))["upstream"][0]),
            Some("mam_id=dredgr-mam-fake-0000-0003")
        );
        assert_eq!(
            cookie(&step(&doc, "cookie-rotated", "test", None)["upstream"][0]),
            Some(format!("mam_id={}", MAM_ID).as_str())
        );
        assert_eq!(step(&doc, "wedge", "grab", None)["upstream"][0]["uri"], "/tor/download.php?tid=4111&fl=1");
    }

    /// Failures: a 403 the `mam_id`'s; any other status but 200, or a type without
    /// `application/json`, fails; `Nothing returned` is no torrents; a conversion that fails
    /// fails the search; the user's class failing fails the add.
    #[test]
    fn myanonamouse_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, items) in [
            ("e403-json", 429, 0),
            ("json-upper", 429, 0),
            ("json-charset", 200, 3),
            ("nothing-with-data", 200, 0),
            ("error-with-data", 200, 3),
            ("object-empty", 429, 0),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["items"].as_array().map_or(0, Vec::len)), (Some(status), items), "{g}");
        }
        for g in ["vip-string", "added-iso", "author-empty-list", "size-null", "seeders-empty"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["class-403", "class-list", "cookie-spaces"] {
            assert_eq!(step(&doc, g, "add", None)["status"], 400, "{g}");
        }
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-429", "search", Some("after"))["upstream"][1]["uri"], "/jsonLoad.php");
    }
}
