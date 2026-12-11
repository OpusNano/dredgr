//! SecretCinema: the model of its site and the case table in its golden, the first tracker on the
//! Gazelle base itself (`GazelleBase` with `GazelleSettings`; DICMusic and BrokenStones share
//! it). The protocol as Prowlarr 2.7.0.5723's `SecretCinema.cs` and
//! `Indexers/Definitions/Gazelle/*.cs` speak it (read as data, custom-code rule): a login by
//! form, `POST <base>login.php` with `username`, `password` and `keeplogged=1`, whose cookies are
//! the session (no cookie setting here); every search is `GET <base>ajax.php?action=browse&
//! order_by=time&order_way=desc[&searchstr=..][&filter_cat[n]=1][&cataloguenumber=tt..]
//! [&artistname=..][&groupname=..][&recordlabel=..]`, redirects not followed (a redirect, `"bad
//! credentials"` or a group named `wrong-creds` means the session ended); the answer
//! `{"status": "success", "response": {"results": [..]}}` in `GazelleApi.cs`'s types read by
//! Newtonsoft: a group with `torrents` (movies, whose director is the `artist`, and music), or
//! one row a group. A torrent's link is `torrents.php?action=download&id=<id>` with `&useToken=1`
//! (capital T) whenever tokens are preferred or required, fetched with the session's cookies. No
//! account and no public API page here: Gazelle's usual answers are assumed (a login answered
//! `302` to `index.php` with the `session` cookie, a wrong one the login page again; pages
//! without a session `302` to `login.php`; numbers as numbers, the time `yyyy-MM-dd HH:mm:ss`,
//! which Prowlarr reads as UTC+2); the recording shows only what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "secretcinema",
    implementation: "SecretCinema",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::greatposterwall::{AJAX, FILES, LOGIN};
    use super::super::{Phase, digest};
    use crate::rig;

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
            "the model changed: `cargo xt compare native secretcinema`"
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

    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    type Ask = (String, String);

    fn upstream(s: &Value) -> Vec<Ask> {
        s["upstream"]
            .as_array()
            .map(|u| {
                u.iter()
                    .map(|x| {
                        (x["method"].as_str().unwrap_or("").to_string(), x["uri"].as_str().unwrap_or("").to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    fn order(s: &Value) -> Vec<i64> {
        items(s)
            .iter()
            .map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(0))
            .collect()
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `searchstr`
    /// (dots as spaces), `filter_cat[1]` (Movies) or `[2]` (Audio) for those exactly (custom ones
    /// too, subcategories ask nothing), `cataloguenumber` with the IMDb id beside the term, a
    /// music search's `artistname` (not `VA`), `groupname`, `recordlabel` (no year); TV with a
    /// term and books ask as a basic search, TMDb, a movie's year, a TV IMDb id and pages past
    /// the first nothing. The add's session is not kept: the first search is redirected, logs
    /// in (`POST login.php`, the form as given) and asks again; so does a session the site
    /// ended, a `"bad credentials"` answer and a group named `wrong-creds`. Tokens preferred or
    /// required put `useToken=1` on every link, free or not; a refusal is not asked again.
    #[test]
    fn secretcinema_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = format!("/{AJAX}?action=browse&order_by=time&order_way=desc");
        let one = |q: &str| vec![("GET".to_string(), format!("{base}{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-b", "movie-q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-b", "movie-imdb", one("&cataloguenumber=tt0111161")),
            ("modes-b", "movie-imdb-q", one("&searchstr=Some+Film&cataloguenumber=tt0111161")),
            ("modes-b", "movie-imdb-bare", one("&cataloguenumber=tt0111161")),
            ("modes-b", "movie-tmdb", vec![]),
            ("modes-b", "movie-year", vec![]),
            (
                "modes-c",
                "music-all",
                one("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            ("modes-c", "music-va", one("&groupname=Some+Album")),
            ("modes-c", "music-year", one("")),
            ("modes-d", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-d", "tv-imdb", vec![]),
            ("modes-d", "book", one("&searchstr=Some+Book")),
            ("cats-a", "movies-hd", vec![]),
            ("cats-a", "audio", one("&filter_cat[2]=1")),
            ("cats-a", "audio-mp3", vec![]),
            ("cats-a", "both", one("&filter_cat[1]=1&filter_cat[2]=1")),
            ("cats-b", "custom-2", one("&filter_cat[2]=1")),
            ("cats-b", "tv", vec![]),
            ("cats-b", "part-mapped", one("&filter_cat[2]=1")),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let login = ("POST".to_string(), format!("/{LOGIN}"));
        let relogged = |q: &str| vec![one(q)[0].clone(), login.clone(), one(q)[0].clone()];
        assert_eq!(upstream(step(&doc, "cats-b", "search", Some("custom"))), relogged("&filter_cat[1]=1"));
        assert_eq!(
            step(&doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!(
                "username={}&password={}&keeplogged=1",
                super::super::greatposterwall::USER,
                super::super::greatposterwall::PASS
            )
        );
        assert_eq!(
            step(&doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(&doc, "login", "search", Some("second"))), one("&searchstr=Some+Film"));
        for (g, case) in [("login", "renewed"), ("bad-creds-warm", "keyword"), ("wrong-creds-warm", "keyword")] {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), relogged("&searchstr=Some+Film"), "{g}");
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102&useToken=1")),
                (200, file("id=9101&useToken=1")),
                (500, file("id=9101&useToken=1")),
                (429, vec![])
            ]
        );
        assert_eq!(grabs("token-required"), [(200, file("id=9101&useToken=1")), (500, file("id=9101&useToken=1"))]);
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9104"))]);
    }

    /// Rows: newest first (ties in the site's order) by a torrent's `time` read as UTC+2 (a
    /// `Z` ignored, an offset first made Prowlarr's local time), a one-row group's `groupTime`
    /// by `CoerceLong` (its digits); every row, no RSS cut, no term filter, the requested
    /// categories kept. Categories by name in any case (none or containing "Select Category":
    /// Movies; an unknown name: left out). Movie titles: the release name decoded and trimmed
    /// when it has a 19xx/20xx year at a boundary, else `Name (Year) Media / Remaster` with
    /// `BDMV` and `SD` replaced; music `Artist - Album (Year) [Format Encoding] [Media]`; ` [Cue]`.
    #[test]
    fn secretcinema_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9303, 9101, 9104, 9105, 9106, 9107, 9108, 9207, 9206, 9204, 9203, 9202, 9201, 9302, 9301, 9103,
                9506, 9505, 9501, 9502, 9503
            ]
        );
        let titles: Vec<&str> = [9102, 9303, 9106, 9107, 9108, 9206, 9202, 9201, 9301, 9103]
            .iter()
            .map(|&id| item(rss, id)["title"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            titles,
            [
                "Some Film (2024) COMPLETE BLURAY / Criterion & Co",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC &amp; x 24bit] [Vinyl]",
                "Spaced & Film.2024.720p",
                "Some Film (2024) HD-DVD / Director's Cut",
                "Some.Film.1999.DVD [Cue]",
                "Other Director - SD Gundam & bdmv Story (2023) [x264 MKV] [WEB]",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) DVD",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) COMPLETE BLURAY / DVDRip Edition",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC Lossless] [CD] [Cue]",
                "Some Film (2024) DVDRip",
            ]
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 10:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        assert_eq!(
            (
                item(rss, 9206)["category"].as_str(),
                item(rss, 9204)["category"].as_str(),
                item(rss, 9503)["category"].as_str()
            ),
            (Some("3000,100002"), Some("2000,100001"), Some("2000,100001"))
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9302, 9506]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(factors, [("1", "1"), ("0", "1"), ("0", "0"), ("0", "1"), ("1", "1"), ("0", "0")]);
        for (g, case, n) in [
            ("paging", "rss", 80),
            ("paging", "limit-big", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 22),
            ("token-required", "rss", 22),
            ("cats-a", "movies", 17),
            ("cats-a", "audio", 5),
            ("cats-a", "both", 22),
            ("cat-empty", "cat-empty", 7),
            ("cat-audio", "cat-audio", 7),
            ("s-name-null", "s-name-null", 0),
            ("torrents-empty", "torrents-empty", 0),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(&doc, g, "search", Some(g)), id).clone();
        let title = |g: &str| one(g, 9101)["title"].as_str().unwrap_or("").to_string();
        for (g, t) in [
            ("rel-number", "2024"),
            ("rel-entities", "A's &amp; B\u{a0}C 2024 A &unknown;"),
            ("rel-entity-year", "Film.2024.x"),
            ("rel-2100", "Some Film (2024) Blu-ray"),
            ("rel-glued", "Some Film (2024) Blu-ray"),
            ("rel-underscore", "Film_2024_1080p"),
            ("rel-blank", "Some Film (2024) Blu-ray"),
            ("media-null", "Some Film (2024)"),
            ("media-sd-lower", "Some Film (2024) DVDRip"),
            ("media-bdmv-dash", "Some Film (2024) COMPLETE BLURAY-Remux"),
            ("media-sdr", "Some Film (2024) SDR"),
            ("media-spaced", "Some Film (2024)   WEB"),
            ("remaster", "Some Film (2024) Blu-ray / Extended & DVDRip Cut"),
            ("remaster-blank", "Some Film (2024) Blu-ray"),
            ("cue-number", "Some.Film.2024.1080p.BluRay.x264-GRP [Cue]"),
        ] {
            assert_eq!(title(g), t, "{g}");
        }
        assert_eq!(
            one("m-media-null", 9301)["title"],
            "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC Lossless] [] [Cue]"
        );
        for (g, date) in [
            ("time-z", "Tue, 10 Nov 2026 10:34:56 +0000"),
            ("time-offset", "Tue, 10 Nov 2026 09:34:56 +0000"),
            ("time-date", "Mon, 09 Nov 2026 22:00:00 +0000"),
        ] {
            assert_eq!(one(g, 9101)["pubDate"], date, "{g}");
        }
        for (g, date) in [
            ("s-gt-text", "Thu, 01 Jan 1970 00:00:00 +0000"),
            ("s-gt-neg", "Thu, 01 Jan 1970 00:00:05 +0000"),
            ("s-gt-fraction", "Sun, 22 Aug 2528 08:26:45 +0000"),
        ] {
            assert_eq!(one(g, 9501)["pubDate"], date, "{g}");
        }
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert!(one("gid-float", 9101)["guid"].as_str().is_some_and(|g| g.ends_with("?id=901.5&torrentid=9101")));
    }

    /// Failures: a status other than 200 (5xx asked again), a redirect, an answer not of
    /// `application/json` (a charset allowed), JSON Newtonsoft refuses (the wrong kind
    /// for a typed field, no `results`) fail the search and back the indexer off; a status
    /// other than `success` (case kept), no `response` or no rows are no releases. A login
    /// that brings no session refuses the add, `forceSave` too.
    #[test]
    fn secretcinema_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in [
            "e400",
            "e401",
            "e403",
            "e429",
            "e500",
            "redirect-login",
            "redirect-other",
            "html",
            "notjson",
            "response-list",
            "results-null",
            "results-missing",
            "list",
            "empty-body",
            "text-plain",
            "no-type",
        ] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(&doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(&doc, "bom", "search", Some("after"))["status"].as_u64()
            ),
            (Some(200), Some(200)),
            "bom: skipped on 3.1"
        );
        for g in [
            "failure",
            "bad-creds-200",
            "failure-rows",
            "status-upper",
            "status-missing",
            "response-null",
            "results-empty",
            "object",
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text"] {
            assert_eq!(items(step(&doc, g, "search", Some("keyword"))).len(), 8, "{g}");
        }
        for case in [
            "id-big",
            "time-null",
            "time-text",
            "time-number",
            "time-zero",
            "time-empty",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "flag-text",
            "missing",
            "time-missing",
            "gid-null",
            "max-text",
            "tags-text",
            "torrents-null",
            "s-gt-null",
            "s-gt-date",
            "s-gt-big",
            "s-size-null",
            "s-seed-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status, after) in [
            ("grab-403", 500, 429),
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-bad", 500, 429),
            ("grab-magnet", 301, 200),
            ("grab-redirect", 200, 200),
            ("grab-login", 500, 429),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in ["add-none", "add-user-only", "add-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}"
            );
        }
        for g in ["login-500", "login-403", "login-429", "login-json", "login-banned"] {
            assert_eq!(step(&doc, g, "force", None)["status"], 400, "{g}");
        }
        assert_eq!(step(&doc, "login-wrong-force", "add", None)["status"], 400);
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
        for (g, asks) in [("c-401", 3), ("c-403", 3), ("c-429", 1), ("c-503", 1)] {
            assert_eq!(
                upstream(step(&clock, g, "search", Some("after"))).len(),
                asks,
                "{g}: a failure the parser sees (401, 403) drops the session, the next search logs in"
            );
        }
    }
}
