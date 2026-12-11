//! DICMusic: the model of its site and the case table in its golden, read by the Gazelle base's own
//! `GazelleParser` (BrokenStones shares both). The protocol as Prowlarr 2.7.0.5723's `DICMusic.cs`
//! and `Indexers/Definitions/Gazelle/*.cs` speak it: a login by form, `POST <base>login.php` with
//! `username`, `password` and `keeplogged=1`, whose cookies are the session, or, for an account
//! with two-factor login, a `cookie` setting sent as given and never logged in again
//! (`GazelleUserPassOrCookieSettings`, GreatPosterWall's); every search is `GET
//! <base>ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//! [&filter_cat[n]=1][&cataloguenumber=tt..][&artistname=..][&groupname=..][&recordlabel=..]`,
//! redirects not followed (a redirect, `"bad credentials"` or a group named `wrong-creds` means the
//! session ended, unless a cookie is set); the answer `{"status": "success", "response":
//! {"results": [..]}}` in `GazelleApi.cs`'s types read by Newtonsoft: a group with `torrents`, or
//! one row a group. Categories `1` Music (Audio) and `2` Applications (PC), by name in the rows;
//! caps for music searches only. A torrent's title is `Artist - Album (Year) [Format Encoding]
//! [Media]` HTML-decoded whole, its poster the group's `cover`; its link is
//! `torrents.php?action=download&id=<id>` with `&usetoken=1` when tokens are preferred or required
//! and the torrent can use one and is not free (Prowlarr's retry without it, for an HTML refusal
//! with tokens preferred, comes after the file is checked and never runs); with tokens required a
//! torrent that can use none and is not free is left out. No account and no public API page here:
//! Gazelle's usual answers are assumed (GreatPosterWall's model of the login and session; numbers
//! as numbers, the time `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with
//! them.
//!
//! The credentials and cookies are GreatPosterWall's fakes. The model and table were built the
//! same way for BrokenStones (its category names, no cookie setting, its category searches).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "dicmusic",
    implementation: "DICMusic",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
pub(super) mod tests {
    //! DICMusic's recording; the checks of what the Gazelle base's own parser does the same on
    //! every site (`common_*`) are BrokenStones' too.

    use serde_json::Value;

    use super::super::greatposterwall::{AJAX, FILES, LOGIN, PASS, USER};
    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    /// A tracker's golden of `phase`, its digest the model's.
    pub(in super::super) fn golden(t: &Tracker, phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(t)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
        doc
    }

    fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"))
    }

    pub(in super::super) fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        group(doc, g)["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    pub(in super::super) type Ask = (String, String);

    pub(in super::super) fn upstream(s: &Value) -> Vec<Ask> {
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

    fn cookies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|u| {
                u["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|p| p[0] == "cookie"))
                    .and_then(|p| p[1].as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect()
    }

    pub(in super::super) fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    pub(in super::super) fn item(s: &Value, id: i64) -> &Value {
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

    /// The browse request with `q` after the base's parameters, alone.
    pub(in super::super) fn one(q: &str) -> Vec<Ask> {
        vec![("GET".to_string(), format!("/{AJAX}?action=browse&order_by=time&order_way=desc{q}"))]
    }

    /// The browse request with `q`, redirected, the login, the request again.
    pub(in super::super) fn relogged(q: &str) -> Vec<Ask> {
        vec![one(q)[0].clone(), ("POST".to_string(), format!("/{LOGIN}")), one(q)[0].clone()]
    }

    /// The requests every site on the base asks alike: `searchstr` (dots as spaces); movie, TV
    /// and book searches (not in the caps) ask as a basic search, with an IMDb id nothing; no
    /// page asked. The add's session is not kept: the first search is redirected, logs in
    /// (`POST login.php`, the form as given) and asks again; so does a session the site ended,
    /// a `"bad credentials"` answer and a group named `wrong-creds`. Tokens preferred or
    /// required put `usetoken=1` on what can use one and is not free; a refusal is never asked
    /// again (the file is checked first, Prowlarr's retry comes after).
    pub(in super::super) fn common_asks(doc: &Value) {
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Album+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-c", "movie-q", one("&searchstr=Some+Film")),
            ("modes-c", "movie-imdb", vec![]),
            ("modes-c", "tv-rss", one("")),
            ("modes-c", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-c", "tv-imdb", vec![]),
            ("modes-c", "book", one("&searchstr=Some+Book")),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        assert_eq!(
            step(doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!("username={USER}&password={PASS}&keeplogged=1")
        );
        assert_eq!(
            step(doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(doc, "login", "search", Some("second"))), one("&searchstr=Some+Album"));
        for (g, case) in [("login", "renewed"), ("bad-creds-warm", "keyword"), ("wrong-creds-warm", "keyword")] {
            assert_eq!(upstream(step(doc, g, "search", Some(case))), relogged("&searchstr=Some+Album"), "{g}");
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102")),
                (200, file("id=9101&usetoken=1")),
                (200, file("id=9507")),
                (500, file("id=9101&usetoken=1"))
            ]
        );
        assert_eq!(grabs("token-required"), [(200, file("id=9101&usetoken=1")), (500, file("id=9101&usetoken=1"))]);
        for g in ["token-enough", "token-large", "token-here", "token-broken"] {
            assert_eq!(grabs(g), [(500, file("id=9101&usetoken=1"))], "{g}");
        }
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9105"))]);
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `searchstr`,
    /// `filter_cat[1]` (Audio) or `[2]` (PC) for those exactly (custom ones too, subcategories
    /// ask nothing), a music search's `artistname` (not `VA`), `groupname`, `recordlabel` (no
    /// year); the rest as every site on the base ([`common_asks`]). A cookie setting is sent as
    /// given, never logs in, and wins over credentials.
    #[test]
    fn dicmusic_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_asks(&doc);
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-b", "music-artist", one("&artistname=Some+Artist")),
            ("modes-b", "music-label", one("&recordlabel=Some+Label")),
            (
                "modes-b",
                "music-all",
                one("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            ("modes-b", "music-va", one("&groupname=Some+Album")),
            ("modes-b", "music-year", one("")),
            ("cats-a", "audio-mp3", vec![]),
            ("cats-a", "pc", one("&filter_cat[2]=1")),
            ("cats-a", "pc-sub", vec![]),
            ("cats-a", "both", one("&filter_cat[1]=1&filter_cat[2]=1")),
            ("cats-b", "custom-2", one("&filter_cat[2]=1")),
            ("cats-b", "movies", vec![]),
            ("cats-b", "part-mapped", one("&filter_cat[1]=1")),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        assert_eq!(upstream(step(&doc, "cats-a", "search", Some("audio"))), relogged("&filter_cat[1]=1"));
        for (g, kind, case) in [
            ("cookie", "add", None),
            ("cookie", "search", Some("rss")),
            ("cookie", "grab", None),
            ("cookie-spaces", "search", Some("rss")),
            ("cookie-and-creds", "add", None),
        ] {
            let s = step(&doc, g, kind, case);
            assert_eq!(
                cookies(s),
                ["session=dredgr-session-fake-0009; other=x"],
                "{g} {kind}: a cookie setting sent as given, spaces too"
            );
            assert!(upstream(s).iter().all(|(m, _)| m == "GET"), "{g} {kind}: no login");
        }
        assert_eq!(
            (
                step(&doc, "cookie", "search", Some("ended"))["status"].as_u64(),
                upstream(step(&doc, "cookie", "search", Some("ended"))).len()
            ),
            (Some(429), 1)
        );
        for case in ["bad-creds", "wrong-creds"] {
            assert_eq!(
                upstream(step(&doc, "cookie-bad-creds", "search", Some(case))),
                one("&searchstr=Some+Album"),
                "{case}"
            );
        }
    }

    /// Rows as every site on the base reads them: newest first (ties in the site's order) by a
    /// torrent's `time` read as UTC (a `Z` or an offset honoured), a one-row group's `groupTime`
    /// as whole seconds (spaces and a sign allowed), else as a date in Prowlarr's local time;
    /// every row, no RSS cut, no term filter. Categories by name in any case (an unknown name,
    /// an empty one or a number: left out). Titles `Artist - Album (Year) [Format Encoding]
    /// [Media]` HTML-decoded once, whole, ` [Cue]`; a one-row group its name. Posters: the
    /// group's `cover`, absolute when it starts `http` (case kept), else joined to the address.
    /// Tokens required leave out what can use none and is not free.
    pub(in super::super) fn common_rows(doc: &Value) {
        let rss = step(doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9101, 9104, 9105, 9106, 9207, 9206, 9204, 9203, 9202, 9201, 9302, 9301, 9103, 9507, 9506, 9505,
                9501, 9502, 9503
            ]
        );
        let titles: Vec<&str> =
            [9101, 9201, 9204, 9301, 9501].iter().map(|&id| item(rss, id)["title"].as_str().unwrap_or("")).collect();
        assert_eq!(
            titles,
            [
                "Some Artist - Some Album (2024) [FLAC Lossless] [CD] [Cue]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC & x Lossless] [CD]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [MP3 V2 (VBR)] [WEB]",
                "Some Vendor - Some App 2.0 (2025) [ ] []",
                "Single Album & Co",
            ]
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 12:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        let base =
            item(rss, 9101)["guid"].as_str().and_then(|g| g.split("torrents.php").next()).unwrap_or("").to_string();
        let covers: Vec<Option<&str>> =
            [9101, 9201, 9301, 9501, 9507].iter().map(|&id| item(rss, id)["attr:coverurl"].as_str()).collect();
        assert_eq!(
            covers,
            [
                Some("https://img.test/cover/901.jpg"),
                Some(format!("{base}static/covers/902.jpg").as_str()),
                None,
                None,
                Some("https://img.test/cover/957.jpg")
            ]
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9105, 9203, 9506]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(factors, [("1", "1"), ("0", "1"), ("0", "0"), ("0", "1"), ("1", "1"), ("0", "1"), ("0", "0")]);
        assert_eq!(
            order(step(doc, "token-required", "search", Some("rss"))),
            [9102, 9101, 9104, 9105, 9207, 9206, 9204, 9203, 9202, 9201, 9301, 9103, 9506, 9505, 9501, 9502, 9503]
        );
        for (g, case, n) in [
            ("paging", "rss", 80),
            ("paging", "limit-big", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 20),
            ("cat-empty", "cat-empty", 5),
            ("cat-number", "cat-number", 5),
            ("s-name-null", "s-name-null", 0),
            ("torrents-empty", "torrents-empty", 0),
        ] {
            assert_eq!(items(step(doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(doc, g, "search", Some(g)), id).clone();
        let title = |g: &str| one(g, 9101)["title"].as_str().unwrap_or("").to_string();
        for (g, t) in [
            ("format-null", "Some Artist - Some Album (2024) [ Lossless] [CD] [Cue]"),
            ("format-entities", "Some Artist - Some Album (2024) [A's &amp; B\u{a0}C A &unknown; Lossless] [CD] [Cue]"),
            ("format-number", "Some Artist - Some Album (2024) [7 Lossless] [CD] [Cue]"),
            ("encoding-spaced", "Some Artist - Some Album (2024) [FLAC   24bit  ] [CD] [Cue]"),
            ("media-null", "Some Artist - Some Album (2024) [FLAC Lossless] [] [Cue]"),
            ("media-entity", "Some Artist - Some Album (2024) [FLAC Lossless] [CD <Promo>] [Cue]"),
            ("rel-year", "Some Artist - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("artist-null", " - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("artist-entities", "A's &amp; B\u{a0}C - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("name-blank", "Some Artist -    (2024) [FLAC Lossless] [CD] [Cue]"),
            ("year-null", "Some Artist - Some Album () [FLAC Lossless] [CD] [Cue]"),
            ("year-float", "Some Artist - Some Album (2024.0) [FLAC Lossless] [CD] [Cue]"),
        ] {
            assert_eq!(title(g), t, "{g}");
        }
        assert_eq!(one("s-name-entities", 9501)["title"], "A's &amp; B\u{a0}C");
        for (g, date) in [
            ("time-iso", "Tue, 10 Nov 2026 12:34:56 +0000"),
            ("time-z", "Tue, 10 Nov 2026 12:34:56 +0000"),
            ("time-offset", "Tue, 10 Nov 2026 11:34:56 +0000"),
            ("time-date", "Tue, 10 Nov 2026 00:00:00 +0000"),
            ("time-fraction", "Tue, 10 Nov 2026 12:34:56 +0000"),
        ] {
            assert_eq!(one(g, 9101)["pubDate"], date, "{g}");
        }
        for (g, date) in [
            ("s-gt-spaced", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("s-gt-neg", "Wed, 31 Dec 1969 23:59:55 +0000"),
            ("s-gt-date", "Tue, 10 Nov 2026 12:00:00 +0100"),
        ] {
            assert_eq!(one(g, 9501)["pubDate"], date, "{g}");
        }
        let cover = |g: &str| one(g, 9101)["attr:coverurl"].as_str().unwrap_or("").to_string();
        let at = |g: &str| {
            item(step(doc, g, "search", Some(g)), 9101)["guid"]
                .as_str()
                .and_then(|u| u.split("torrents.php").next())
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(one("cover-null", 9101)["attr:coverurl"], Value::Null);
        for (g, rest) in [
            ("cover-relative", "static/covers/901.jpg"),
            ("cover-rooted", "static/covers/901.jpg"),
            ("cover-upper", "HTTPS://img.test/cover/901.jpg"),
            ("cover-number", "7"),
        ] {
            assert_eq!(cover(g), format!("{}{rest}", at(g)), "{g}");
        }
        assert_eq!(cover("cover-query"), "https://img.test/cover.php?id=901&s=2");
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert_eq!(one("size-neg", 9101)["size"], "-5");
        assert!(one("gid-float", 9101)["guid"].as_str().is_some_and(|g| g.ends_with("?id=901.5&torrentid=9101")));
    }

    /// Rows as every site on the base reads them ([`common_rows`]); DICMusic's categories: none
    /// or containing "Select Category" Music, `Audio` (not its name) left out, the requested
    /// categories kept.
    #[test]
    fn dicmusic_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_rows(&doc);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let cats: Vec<&str> = [9202, 9203, 9204, 9206, 9207, 9302, 9502, 9503]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            cats,
            [
                "3000,100001",
                "3000,100001",
                "4000,100002",
                "3000,100001",
                "3000,100001",
                "4000,100002",
                "4000,100002",
                "3000,100001"
            ]
        );
        for (g, case, n) in
            [("cats-a", "audio", 16), ("cats-a", "pc", 4), ("cats-a", "both", 20), ("cat-audio", "cat-audio", 5)]
        {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
    }

    /// Failures every site on the base meets alike: a status other than 200 (5xx asked again),
    /// a redirect, an answer not of `application/json` (a charset allowed), JSON Newtonsoft
    /// refuses (the wrong kind for a typed field, no `results`) fail the search and back
    /// the indexer off; a status other than `success` (case kept), no `response` or no rows are
    /// no releases. A one-row group's `groupTime` neither whole seconds nor a date
    /// ("yesterday", "2 hours ago", a fraction, empty) fails the search. A login that brings no
    /// session refuses the add, `forceSave` too; so do the adds of `adds` (no credentials) and
    /// the forced adds of `forced`.
    pub(in super::super) fn common_fails(doc: &Value, clock: &Value, adds: &[&str], forced: &[&str]) {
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
                    step(doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(doc, "bom", "search", Some("after"))["status"].as_u64()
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
            let s = step(doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text"] {
            assert_eq!(items(step(doc, g, "search", Some("keyword"))).len(), 6, "{g}");
        }
        for case in [
            "id-big",
            "time-text",
            "time-number",
            "time-zero",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "flag-text",
            "missing",
            "gid-null",
            "max-text",
            "tags-text",
            "torrents-null",
            "s-gt-null",
            "s-gt-text",
            "s-gt-ago",
            "s-gt-big",
            "s-gt-fraction",
            "s-gt-empty",
            "s-size-null",
            "s-seed-text",
        ] {
            assert_eq!(step(doc, case, "search", Some(case))["status"], 429, "{case}");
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
                    step(doc, g, "grab", None)["status"].as_u64(),
                    step(doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in adds {
            assert_eq!(
                (step(doc, g, "add", None)["status"].as_u64(), upstream(step(doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}"
            );
        }
        for g in forced {
            assert_eq!(step(doc, g, "force", None)["status"], 400, "{g}");
        }
        assert_eq!(step(doc, "login-wrong-force", "add", None)["status"], 400);
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
        for (g, asks) in [("c-401", 3), ("c-403", 3), ("c-429", 1), ("c-503", 1)] {
            assert_eq!(
                upstream(step(clock, g, "search", Some("after"))).len(),
                asks,
                "{g}: a failure the parser sees (401, 403) drops the session"
            );
        }
    }

    /// Failures as every site on the base ([`common_fails`]); a blank cookie refuses the add,
    /// and a cookie and credentials on a site the cookie is not a session of.
    #[test]
    fn dicmusic_fails_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let clock = golden(&super::TRACKER, Phase::Clocked);
        common_fails(
            &doc,
            &clock,
            &["add-none", "add-user-only", "add-blank", "add-cookie-blank", "add-none-force"],
            &["login-500", "login-403", "login-429", "login-json", "login-banned", "cookie-and-creds"],
        );
    }
}
