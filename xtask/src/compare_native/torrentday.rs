//! TorrentDay: the model of its JSON search and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentDay.cs` speaks it (read as data, custom-code rule):
//! no login; the user's browser cookie (a setting) on every request; a search is
//! `GET <base>t.json?<cat>;<cat>..[;free];q=[<imdb>+]<term>`, answered with a JSON list of
//! torrents read as Newtonsoft's `dynamic` reads them (`name`, `t`, `c`, `size`, `files`,
//! `completed`, `seeders`, `leechers`, `ctime`, `imdb-id`, `download-multiplier`). A file is
//! `download.php/<t>/<t>.torrent`, fetched with the cookie. No account and no public page of the
//! site: the refusal of a stale cookie (a redirect to `login.php`, which Prowlarr's parser names)
//! and the fields Prowlarr does not read are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentday",
    implementation: "TorrentDay",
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

    const COOKIE: &str = "uid=1234567; pass=dredgr-pass-fake-0000-0001";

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
            "the model changed: `cargo xt compare native torrentday`"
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

    /// The searches: the site's categories joined by `;` (all of them when none is asked), the
    /// IMDb id and `+` before the term, a show's term cleaned with its episode, no paging; the
    /// cookie on searches and files.
    #[test]
    fn torrentday_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let all = "25;96;11;5;103;3;21;22;13;44;48;1;24;104;32;31;33;46;82;14;26;7;34;2;10;4;18;8;9;17;27;23;41;16;29;42;20;102;30;95;47;43;45;28;12;19;6;15;";
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "q=lead++and+++trail"),
            ("modes-a", "movie-q-special", "q=Caf%C3%A9+%26+co+%2B1+%22quoted%22+a%E2%80%99b%E2%80%93c+100%25+x_y"),
            ("modes-b", "movie-imdb", "q=tt0111161+"),
            ("modes-b", "movie-imdb-q", "q=tt0111161+Some+Film"),
            ("modes-c", "tv-q-special", "q=Caf%C3%A9++co+%2B1+quoted"),
            ("modes-c", "tv-season", "q=Some+Show+S01"),
            ("modes-d", "tv-imdb-only", "q=tt0320037+S01E02"),
        ];
        for (g, case, q) in want {
            assert_eq!(
                step(&doc, g, "search", Some(case))["upstream"][0]["uri"],
                format!("/t.json?{all}{q}"),
                "{g} {case}"
            );
        }
        assert_eq!(
            step(&doc, "cats-a", "search", Some("mixed"))["upstream"][0]["uri"],
            "/t.json?25;11;5;103;21;44;1;32;7;q="
        );
        assert_eq!(
            step(&doc, "freeleech", "search", Some("keyword"))["upstream"][0]["uri"],
            "/t.json?25;96;11;5;103;3;21;22;13;44;48;1;free;q=film"
        );
        assert_eq!(step(&doc, "paging", "search", Some("offset-only"))["upstream"].as_array().map(Vec::len), Some(0));
        let grab = &step(&doc, "cookie-spaces", "grab", None)["upstream"][0];
        assert!(
            grab["headers"].as_array().expect("headers").iter().any(|h| h[0] == "cookie" && h[1] == COOKIE),
            "{grab}"
        );
        assert_eq!(
            step(&doc, "filter-a", "search", Some("four"))["items"].as_array().map(Vec::len),
            Some(15),
            "no term filter: a show's search keeps the films"
        );
    }

    /// Failures: a 401 asked again and its answer read; 403 and 404 read (HTML fails, JSON is
    /// read); a redirect followed (to `login.php`: not JSON, fails); Newtonsoft's comments and
    /// single quotes read, a byte-order mark and trailing text not; 429 an hour, `Retry-After`
    /// as the generic ladder has it.
    #[test]
    fn torrentday_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 200, 2),
            ("e403", 429, 1),
            ("e403-json", 200, 1),
            ("e500", 429, 3),
            ("redirect-login", 429, 2),
            ("redirect-page", 200, 2),
            ("comment", 200, 1),
            ("single-quotes", 200, 1),
            ("bom", 429, 1),
            ("trailing", 429, 1),
            ("object", 429, 1),
            ("object-empty", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        for g in [
            "t-text",
            "cat-missing",
            "size-null",
            "files-big",
            "seeders-empty",
            "ctime-ms",
            "factor-empty",
            "name-object",
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-429", 3600),
            ("c-429-after", 300),
            ("c-503", 60),
            ("c-html", 60),
            ("c-row-bad", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
