//! SceneHD: the model of its JSON API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SceneHD.cs` speaks it (read as data, custom-code rule): no
//! login; the user's passkey (32 characters) in every search's query; a search is
//! `GET <base>browse.php?api=&passkey=<key>&search=[<imdb> ]<term>[&cat=<id>,<id>..]`, answered
//! with a JSON list of torrents read field by field as Newtonsoft's `Value<T>` converts them
//! (`id`, `name`, `added`, `is_freeleech`, `category`, `size`, `times_completed`, `numfiles`,
//! `seeders`, `leechers`, `imdbid`). A file is `download.php?id=<id>&passkey=<key>`, no cookie.
//! No account and no public page of the site: the shapes of the site's values (texts or numbers)
//! and its answer to a wrong passkey (a text naming it, which Prowlarr's parser looks for) are
//! assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "scenehd",
    implementation: "SceneHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    /// 32 characters, as Prowlarr's validator asks; fake, its dashes keep it from looking like a
    /// secret to the pre-push check.
    const PASSKEY: &str = "dredgr-fake-scenehd-key-00000001";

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
            "the model changed: `cargo xt compare native scenehd`"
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

    /// The searches: the passkey, the IMDb id (movies) before the term trimmed and cleaned, a
    /// show's episode, the site's categories joined by `,`; books asked; no paging, no term
    /// filter; the file's link with the passkey as written.
    #[test]
    fn scenehd_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let at = |rest: &str| format!("/browse.php?api=&passkey={}&search={rest}", PASSKEY);
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "lead++and+++trail"),
            ("modes-b", "movie-imdb-q", "tt0111161+Some+Film"),
            ("modes-b", "book", "Some+Book+Part+2"),
            ("modes-c", "tv-season-ep", "Some+Show+S01E02"),
            ("modes-d", "tv-season-only", "S03"),
            ("cats-a", "mixed", "&cat=2%2C8%2C5%2C7%2C22"),
        ];
        for (g, case, rest) in want {
            assert_eq!(step(&doc, g, "search", Some(case))["upstream"][0]["uri"], at(rest), "{g} {case}");
        }
        for (g, case) in [("modes-d", "tv-imdb"), ("cats-b", "unmapped"), ("paging", "offset-only")] {
            assert_eq!(step(&doc, g, "search", Some(case))["upstream"].as_array().map(Vec::len), Some(0), "{g} {case}");
        }
        assert_eq!(step(&doc, "filter", "search", Some("none"))["items"].as_array().map(Vec::len), Some(15));
        assert_eq!(
            step(&doc, "passkey-odd", "grab", None)["upstream"][0]["uri"],
            "/download.php?id=4203&passkey=dredgr-fake-scenehd%20key+000/0=1&"
        );
    }

    /// Failures: any status but 429 and 5xx read (a 401's `[]` is no releases, a 403's list
    /// read); a redirect followed; the refusal, a byte-order mark and `{}` fail; an empty answer
    /// refuses the add; the refusal backs off a minute, 429 an hour, `Retry-After` as the
    /// generic ladder has it.
    #[test]
    fn scenehd_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 200, 1),
            ("e403-json", 200, 1),
            ("e500", 429, 3),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
            ("refused", 429, 1),
            ("refused-in-list", 429, 1),
            ("bom", 429, 1),
            ("object-empty", 429, 1),
            ("comment", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        assert_eq!(step(&doc, "add-empty", "add", None)["status"], 400);
        let clock = golden(Phase::Clocked);
        for (g, backoff) in
            [("c-refused", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-html", 60), ("c-row-bad", 60)]
        {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
