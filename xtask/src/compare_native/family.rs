//! The rest of the AvistaZ family: CinemaZ, PrivateHD and ExoticaZ. Prowlarr 2.7.0.5723 builds each
//! on the AvistaZ base (`Indexers/Definitions/Avistaz/*.cs`): the same login, search request,
//! failures and rate limit as AvistaZ's (`avistaz.rs`, its model reused here); what differs is the
//! caps (CinemaZ: no TVDb or TMDb ids; ExoticaZ: keyword search only, eight categories with names),
//! the episode term (AvistaZ alone overrides it to send `E<ep>` without a season) and, for
//! ExoticaZ, the categories of a row (read from its `category` object's keys, not its type). So
//! each table has the modes, categories and rows where they differ, and the base's handshake and
//! failures once more to show they are AvistaZ's. No clocked groups: the back-off code is the
//! base's, recorded for AvistaZ. AnimeZ (own query, parser and an authenticated download) has its
//! own table (`animez.rs`), which takes [`base`] too.

use serde_json::{Value, json};

use super::avistaz::{TORRENTS, json_route, login, rows, search, site, site_login_fails, site_with};
use super::{Group, Step, Tracker};

pub const CINEMAZ: Tracker = Tracker {
    name: "cinemaz",
    implementation: "CinemaZ",
    groups: cinemaz,
    clocked: none,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const PRIVATEHD: Tracker = Tracker {
    name: "privatehd",
    implementation: "PrivateHD",
    groups: privatehd,
    clocked: none,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const EXOTICAZ: Tracker = Tracker {
    name: "exoticaz",
    implementation: "ExoticaZ",
    groups: exoticaz,
    clocked: none,
    request_headers: &[],
    preset: None,
    api_host: false,
};

fn none() -> Vec<Group> {
    Vec::new()
}

/// The groups every member has: the rows and a grab, a token run out (401) with the test
/// action, a refused login then a working one, an add without credentials, and failures.
pub(super) fn base(rows: fn() -> Vec<Value>, site: fn(&str, &[Value]) -> Value) -> Vec<Group> {
    let few = move || rows()[..3].to_vec();
    let mut g = vec![
        Group {
            name: "rows",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokr", &rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "expired",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokx1", &few()) },
                Step::Add { force: false },
                search("before", &[("t", "search"), ("q", "x")]),
                Step::Site { site: site("tokx2", &few()) },
                search("after", &[("t", "search"), ("q", "x")]),
                Step::Test,
            ],
        },
        Group {
            name: "auth401",
            settings: login(&[]),
            steps: vec![
                Step::Site {
                    site: site_login_fails(401, "application/json", r#"{"message":"Invalid username or password."}"#),
                },
                Step::Add { force: false },
                Step::Site { site: site("tokauth", &few()) },
                Step::Retry,
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        },
        Group {
            name: "add-none",
            settings: Vec::new(),
            steps: vec![Step::Site { site: site("toknone", &few()) }, Step::Add { force: false }],
        },
        Group {
            name: "freeleech",
            settings: login(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site("tokfl", &few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        },
    ];
    let failing: [(&'static str, Value); 3] = [
        ("e500", json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true)),
        ("e429", json_route(None, TORRENTS, 429, &json!({"message": "Too Many Attempts."}), true)),
        (
            "html",
            json!({"path": TORRENTS, "status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>maintenance</html>", "needs_session": true}),
        ),
    ];
    for (n, (name, route)) in failing.into_iter().enumerate() {
        let token = format!("tokf{n}");
        g.push(Group {
            name,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site(&token, &few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(&token, route, 401) },
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        });
    }
    g
}

/// The search modes and categories of a member whose caps are AvistaZ's or near them (CinemaZ,
/// PrivateHD): which ids each mode sends and the episode term without AvistaZ's override.
fn movie_tv_modes() -> Vec<Group> {
    let few = || rows()[..3].to_vec();
    vec![
        Group {
            name: "modes-tv",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokt", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Running Man"), ("season", "1"), ("ep", "2")]),
                search("tv-q-ep-only", &[("t", "tvsearch"), ("q", "Running Man"), ("ep", "323")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Show"), ("season", "0"), ("ep", "5")]),
                search("tv-season0-only", &[("t", "tvsearch"), ("q", "Show"), ("season", "0")]),
                search("tv-q-season", &[("t", "tvsearch"), ("q", "Old Show"), ("season", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt1234567"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb-ep-only", &[("t", "tvsearch"), ("imdbid", "tt1234567"), ("ep", "7")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search("tv-genre", &[("t", "tvsearch"), ("q", "Drama Show"), ("genre", "Drama")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Show"), ("season", "2024"), ("ep", "01/15")]),
            ],
        },
        Group {
            name: "modes-movie",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokm", &few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278")]),
                search("movie-q", &[("t", "movie"), ("q", "The Host")]),
                search("movie-genre", &[("t", "movie"), ("q", "The Host"), ("genre", "Horror")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "modes-cats",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc", &few()) },
                Step::Add { force: false },
                Step::Caps,
                search("cat-movies-hd", &[("t", "search"), ("q", "x"), ("cat", "2040")]),
                search("cat-uhd-tvhd", &[("t", "search"), ("q", "x"), ("cat", "2045,5040")]),
                search("cat-movies", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
                search("cat-tv-sd", &[("t", "tvsearch"), ("q", "x"), ("cat", "5030")]),
                search("cat-other", &[("t", "search"), ("q", "x"), ("cat", "6000")]),
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("limit-20", &[("t", "search"), ("q", "x"), ("limit", "20")]),
            ],
        },
    ]
}

fn cinemaz() -> Vec<Group> {
    let mut g = movie_tv_modes();
    g.extend(base(rows, site));
    g
}

fn privatehd() -> Vec<Group> {
    cinemaz()
}

/// ExoticaZ's rows: AvistaZ's, each with a `category` object of ExoticaZ's ids (its type and
/// quality are not what it reads), and the shapes that object can take: two ids, an id it does
/// not map, none, null; a type AvistaZ does not know.
fn exoticaz_rows() -> Vec<Value> {
    let mut r = rows();
    let cats = [
        json!({"1": "Video Clip"}),
        json!({"2": "Video Pack", "3": "Siterip Pack"}),
        json!({"5": "DVD"}),
        json!({"6": "BluRay"}),
        json!({"7": "Photo Pack"}),
        json!({"8": "Books & Magazines"}),
        json!({"4": "Pornstar Pack", "6": "BluRay"}),
        json!({"99": "Unknown"}),
        json!({}),
        json!({"1": "Video Clip"}),
        json!({"3": "Siterip Pack"}),
        json!({"1": "Video Clip"}),
    ];
    for (row, c) in r.iter_mut().zip(cats) {
        row["category"] = c;
    }
    // A type AvistaZ's parser refuses and none at all: not ExoticaZ's to read.
    r[9]["type"] = json!("Anime");
    r[11]["type"] = Value::Null;
    r
}

/// AvistaZ's site serving ExoticaZ's rows, with row 107's `category` keys out of order
/// (`"6"` before `"4"`): which order the release's categories keep. (`json!` sorts keys; the
/// answer's text is changed after.)
fn exo_site(token: &str, data: &[Value]) -> Value {
    let mut s = site(token, data);
    let body = s["routes"][1]["body"].as_str().expect("the search route's body").replace(
        r#""category":{"4":"Pornstar Pack","6":"BluRay"}"#,
        r#""category":{"6":"BluRay","4":"Pornstar Pack"}"#,
    );
    s["routes"][1]["body"] = json!(body);
    s
}

fn exoticaz() -> Vec<Group> {
    let site = exo_site;
    let few = || exoticaz_rows()[..3].to_vec();
    let mut g = vec![
        Group {
            name: "modes",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokt", &few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Clip")]),
                search("tv", &[("t", "tvsearch"), ("q", "Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Show"), ("ep", "323")]),
                search("movie", &[("t", "movie"), ("q", "Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("music", &[("t", "music"), ("q", "Album")]),
                search("book", &[("t", "book"), ("q", "Magazine")]),
            ],
        },
        Group {
            name: "modes-cats",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc", &few()) },
                Step::Add { force: false },
                search("cat-x264", &[("t", "search"), ("q", "x"), ("cat", "6040")]),
                search("cat-dvd", &[("t", "search"), ("q", "x"), ("cat", "6010")]),
                search("cat-xxx", &[("t", "search"), ("q", "x"), ("cat", "6000")]),
                search("cat-custom", &[("t", "search"), ("q", "x"), ("cat", "100005")]),
                search("cat-custom-pack", &[("t", "search"), ("q", "x"), ("cat", "100003")]),
                search("cat-movies-hd", &[("t", "search"), ("q", "x"), ("cat", "2040,6010")]),
                search("cat-movies", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
            ],
        },
        Group {
            name: "rows-cats",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokrc", &exoticaz_rows()) },
                Step::Add { force: false },
                search("cat-imageset", &[("t", "search"), ("q", "x"), ("cat", "6060")]),
                search("cat-xxx", &[("t", "search"), ("q", "y"), ("cat", "6000")]),
                search("cat-custom", &[("t", "search"), ("q", "z"), ("cat", "100006")]),
            ],
        },
    ];
    // Each in a group of its own: a failure backs the indexer off.
    for (name, value) in [("cat-null", Value::Null), ("cat-list", json!(["1"])), ("cat-number-key", json!({"1": 5}))] {
        let token = format!("tok{name}");
        let mut r = exoticaz_rows()[0].clone();
        r["category"] = value;
        g.push(Group {
            name,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site(&token, &few()) },
                Step::Add { force: false },
                Step::Site { site: site(&token, &[r, exoticaz_rows()[1].clone()]) },
                search(name, &[("t", "search"), ("q", name)]),
            ],
        });
    }
    g.extend(base(exoticaz_rows, exo_site));
    g
}

/// What the recordings show of Prowlarr's CinemaZ, PrivateHD and ExoticaZ (goldens
/// `native/<member>.json`): the rule dredgr's family follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    fn golden(t: &Tracker) -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/{}.json", rig::pin("PROWLARR_VERSION"), t.name));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(t, Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native {}`",
            t.name
        );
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

    fn search<'a>(doc: &'a Value, g: &str, case: &str) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == "search" && s["case"] == case)
            .unwrap_or_else(|| panic!("{g} {case}"))
    }

    /// The search requests the site got for a step (the query after `torrents?in=1&`).
    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| u["uri"].as_str()?.strip_prefix("/api/v1/jackett/torrents?in=1&").map(str::to_string))
            .collect()
    }

    /// CinemaZ and PrivateHD ask AvistaZ's queries, but an episode without a season (or of
    /// season 0) is left out of the term (no `E323`), and CinemaZ, without TVDb and TMDb ids in
    /// its caps, asks nothing for them.
    #[test]
    fn cinemaz_and_privatehd_ask_the_bases_queries() {
        for (t, ids) in [(&super::CINEMAZ, false), (&super::PRIVATEHD, true)] {
            let doc = golden(t);
            let want: &[(&str, &str, Option<&str>)] = &[
                ("modes-tv", "tv-q-season-ep", Some("type=0&limit=50&search=Running+Man+S01E02")),
                ("modes-tv", "tv-q-ep-only", Some("type=0&limit=50&search=Running+Man")),
                ("modes-tv", "tv-season0", Some("type=0&limit=50&search=Show")),
                ("modes-tv", "tv-season0-only", Some("type=0&limit=50&search=Show")),
                ("modes-tv", "tv-q-season", Some("type=0&limit=50&search=Old+Show+S02")),
                ("modes-tv", "tv-imdb", Some("type=0&limit=50&imdb=tt1234567&search=S01E02")),
                ("modes-tv", "tv-imdb-ep-only", Some("type=0&limit=50&imdb=tt1234567&search=")),
                ("modes-tv", "tv-tvdb", ids.then_some("type=0&limit=50&tvdb=81189&search=S01")),
                ("modes-tv", "tv-daily", Some("type=0&limit=50&search=Show+2024.01.15")),
                ("modes-movie", "movie-tmdb", ids.then_some("type=0&limit=50&tmdb=278")),
                ("modes-movie", "movie-genre", Some("type=0&limit=50&tags=Horror&search=The+Host")),
                ("modes-movie", "book", None),
                ("modes-cats", "cat-tv-sd", Some("type=2&limit=50&video_quality[]=1&search=x")),
                ("modes-cats", "cat-other", None),
                ("modes-cats", "limit-offset", None),
                ("modes-cats", "limit-20", Some("type=0&limit=20&search=x")),
            ];
            for (g, case, query) in want {
                let s = search(&doc, g, case);
                assert_eq!(
                    asked(s),
                    query.map(str::to_string).into_iter().collect::<Vec<_>>(),
                    "{} {g} {case}",
                    t.name
                );
                assert_eq!(s["status"], 200, "{} {g} {case}", t.name);
            }
        }
    }

    /// ExoticaZ: keyword search only in its caps, but TV, movie and music searches are still
    /// asked as keyword searches with the base's term (an id it does not take asks nothing; a
    /// book search nothing). Its categories map to `type` as the base's do: one tracker id is
    /// its `type`, more are `0`; a standard category asked with its children's
    /// `video_quality[]` filter all the same.
    #[test]
    fn exoticaz_asks_keyword_searches_by_its_categories() {
        let doc = golden(&super::EXOTICAZ);
        let want: &[(&str, &str, Option<&str>)] = &[
            ("modes", "tv", Some("type=0&limit=50&search=Show+S01E02")),
            ("modes", "tv-ep-only", Some("type=0&limit=50&search=Show")),
            ("modes", "movie", Some("type=0&limit=50&search=Film")),
            ("modes", "movie-imdb", None),
            ("modes", "music", Some("type=0&limit=50&search=Album")),
            ("modes", "book", None),
            ("modes-cats", "cat-x264", Some("type=0&limit=50&search=x")),
            ("modes-cats", "cat-dvd", Some("type=5&limit=50&search=x")),
            ("modes-cats", "cat-custom", Some("type=5&limit=50&search=x")),
            ("modes-cats", "cat-custom-pack", Some("type=3&limit=50&search=x")),
            (
                "modes-cats",
                "cat-movies-hd",
                Some("type=5&limit=50&video_quality[]=2&video_quality[]=7&video_quality[]=3&search=x"),
            ),
            ("modes-cats", "cat-movies", None),
        ];
        for (g, case, query) in want {
            assert_eq!(
                asked(search(&doc, g, case)),
                query.map(str::to_string).into_iter().collect::<Vec<_>>(),
                "{g} {case}"
            );
        }
    }

    /// ExoticaZ reads a row's categories from the keys of its `category` object, in the
    /// answer's order, each key's standard and custom category (one twice when two keys give
    /// it); a row none of whose keys it maps is dropped; a row of a type AvistaZ refuses is
    /// read. A `category` null, a list, or with a number fails the search.
    #[test]
    fn exoticaz_reads_categories_from_the_keys() {
        let doc = golden(&super::EXOTICAZ);
        let items = search(&doc, "rows", "rss")["items"].as_array().expect("items").clone();
        let cats: Vec<(&str, &str)> =
            items.iter().map(|i| (i["title"].as_str().unwrap(), i["category"].as_str().unwrap())).collect();
        assert_eq!(cats.len(), 9, "{cats:?}");
        for (title, want) in [
            ("Running Man E323 720p WEB-DL", "6050,100002,6050,100003"),
            ("Upper Case Show S02 2160p", "6040,100006,6050,100004"),
            ("Nothing Known", "6040,100001"),
            ("No Quality At All", "6040,100001"),
        ] {
            assert!(cats.contains(&(title, want)), "{title}: {cats:?}");
        }
        for gone in ["Café & <Spécial> \"Quoted\" 720p", "Huge Pack S01-S10 1080p", "Parasite 2019 2160p UHD"] {
            assert!(!cats.iter().any(|(t, _)| *t == gone), "{gone}");
        }
        for case in ["cat-null", "cat-list", "cat-number-key"] {
            assert_eq!(search(&doc, case, case)["status"], 429, "{case}");
        }
        assert_eq!(search(&doc, "rows-cats", "cat-imageset")["items"].as_array().map(Vec::len), Some(2));
        assert_eq!(search(&doc, "rows-cats", "cat-custom")["items"].as_array().map(Vec::len), Some(2));
    }

    /// The base's handshake and failures, as AvistaZ's: an add logs in twice
    /// (four requests), a token run out is logged in again, a refused login refuses the add
    /// with the site's message, an add without credentials is refused naming them before the
    /// site is asked; a 500 is asked three times, a 429 and an HTML answer once, each answered
    /// 429 with `Retry-After`.
    #[test]
    fn the_family_shares_avistazs_handshake_and_failures() {
        for t in [&super::CINEMAZ, &super::PRIVATEHD, &super::EXOTICAZ] {
            let doc = golden(t);
            let first = |g: &str, kind: &str| {
                group(&doc, g)["steps"]
                    .as_array()
                    .expect("steps")
                    .iter()
                    .find(|s| s["step"] == kind)
                    .cloned()
                    .unwrap_or_else(|| panic!("{} {g} {kind}", t.name))
            };
            assert_eq!(first("rows", "add")["upstream"].as_array().map(Vec::len), Some(4), "{}", t.name);
            assert_eq!(search(&doc, "expired", "after")["upstream"].as_array().map(Vec::len), Some(3), "{}", t.name);
            let refused = first("auth401", "add");
            assert_eq!(
                (refused["status"].as_u64(), refused["errors"][0]["errorMessage"].as_str()),
                (Some(400), Some("Invalid username or password.")),
                "{}",
                t.name
            );
            let none = first("add-none", "add");
            let fields: Vec<&str> =
                none["errors"].as_array().expect("errors").iter().filter_map(|e| e["propertyName"].as_str()).collect();
            assert_eq!(
                (none["status"].as_u64(), fields, none["upstream"].as_array().map(Vec::len)),
                (Some(400), vec!["Username", "Password", "Pid"], Some(0)),
                "{}",
                t.name
            );
            for (g, n) in [("e500", 3), ("e429", 1), ("html", 1)] {
                let s = search(&doc, g, "keyword");
                assert_eq!(
                    (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                    (Some(429), Some(n)),
                    "{} {g}",
                    t.name
                );
            }
            assert_eq!(
                asked(search(&doc, "freeleech", "keyword")),
                ["type=0&limit=50&discount[]=1&search=x"],
                "{}",
                t.name
            );
        }
    }
}
