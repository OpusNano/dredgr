//! The SpeedApp family: SpeedApp.io and RetroFlix, the model of their JSON API and
//! the case tables in their goldens. The protocol as Prowlarr 2.7.0.5723's `Indexers/Definitions/SpeedApp/
//! SpeedAppBase.cs`, `SpeedApp.cs` and `RetroFlix.cs` speak it (read as data, custom-code rule):
//! a JSON login (`POST api/login`, `{"username": <email>, "password": ..}`) answering
//! `{"token": ..}`, kept in the hidden setting `apiKey`; searches `GET api/torrent?itemsPerPage=
//! ..&sort=torrent.createdAt&direction=desc[&page=..](&imdbId=..|&search=..)[&season=..]
//! [&episode=..][&categories[]=..]` with `Authorization: Bearer <token>`, a 401 logging in again;
//! a JSON list of torrents; files at `api/torrent/<id>/download` with the token. No account and
//! no public API documentation: the site's answer to a missing or wrong token (401 with a JSON
//! message), to a wrong login and the shapes of its values are assumed.
//!
//! RetroFlix is the base with its own categories, a spacing of 2.1 s and a seed time of 120 h:
//! a smaller table shows it is the base's.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "speedapp",
    implementation: "SpeedApp",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const RETROFLIX: Tracker = Tracker {
    name: "retroflix",
    implementation: "RetroFlix",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    fn golden(t: &Tracker, phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(t)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
        doc
    }

    fn group<'a>(doc: &'a Value, name: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    #[test]
    fn the_goldens_are_of_these_models() {
        golden(&super::TRACKER, Phase::Cases);
        golden(&super::TRACKER, Phase::Clocked);
        golden(&super::RETROFLIX, Phase::Cases);
    }

    /// Prowlarr keeps the token of the indexer's last login in the stored setting `apiKey`
    /// (`kept`: after the add, and after the site's new token met by a test), always the token
    /// the last search sent; what the import reads (`dredgr_native::stored_session`).
    #[test]
    fn the_token_is_kept_in_api_key() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let kept: Vec<&str> = group(&doc, "kept")["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .filter(|s| s["step"] == "stored")
            .map(|s| s["kept"]["settings_api_key"].as_str().expect("a token"))
            .collect();
        assert_eq!(kept, ["tokk1", "tokk1", "tokk2", "tokk2"]);
        let (name, session) = dredgr_native::stored_session("SpeedApp", &serde_json::json!({"apiKey": "tokk2"}))
            .expect("SpeedApp keeps one");
        assert!(doc["stored_settings"].as_array().expect("names").contains(&serde_json::json!(name)), "{name}");
        assert_eq!(session, Some(vec![("token".to_string(), "tokk2".to_string())]));
        assert_eq!(
            dredgr_native::stored_session("RetroFlix", &serde_json::json!({"apiKey": null})),
            Some(("apiKey", None))
        );
    }

    /// The login and the searches as Prowlarr sends them (`modes-tv`'s add): a bare `Bearer`
    /// first, turned away, then the JSON login and the search with its token.
    #[test]
    fn prowlarr_searches_before_it_logs_in() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let add = &group(&doc, "modes-tv")["steps"][1]["upstream"];
        let asked: Vec<(&str, &str, u64)> = add
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                (u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"].as_u64().unwrap_or(0))
            })
            .collect();
        let search = "/api/torrent?itemsPerPage=100&sort=torrent.createdAt&direction=desc&search=";
        assert_eq!(asked, [("GET", search, 401), ("POST", "/api/login", 200), ("GET", search, 200)]);
        assert_eq!(add[1]["body"], r#"{"username":"dredgr@example.test","password":"dredgrpass"}"#);
    }
}
