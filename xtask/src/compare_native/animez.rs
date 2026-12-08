//! AnimeZ: Prowlarr 2.7.0.5723's `AnimeZ.cs` on the AvistaZ base
//! (`Indexers/Definitions/Avistaz/*.cs`). The same login and
//! failures as the base (AvistaZ's model reused); what AnimeZ does differently, and so what this
//! table asks:
//!
//! - its own query: `limit`, a `format[]` per tracker category asked for, `page`, `freeleech=1`;
//!   no `in`, `type`, `tags`, `discount[]` or resolution filter;
//! - its caps: TV (`q`, `season`, `ep`), movie (`q`), book (`q`, asking nothing: the base's book
//!   search is empty), ten named categories keyed by text (`TV`, `MANGA`, ...);
//! - its rows: categories from `format`, the title from `release_title` before `file_name`;
//! - its grab: the file asked with `Authorization: Bearer <token>` and JSON accepted, logging in
//!   again once when the site answers 401 (the only member whose files need the token).
//!
//! A failed grab is followed by a search in its group: whether the grab backed the indexer off.
//! No clocked groups: the back-off code is the base's.

use serde_json::{Value, json};

use super::avistaz::{AUTH, json_route, login, rows, search, site};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "animez",
    implementation: "AnimeZ",
    groups,
    clocked: none,
    request_headers: &[],
    preset: None,
    api_host: false,
};

fn none() -> Vec<Group> {
    Vec::new()
}

/// AnimeZ's rows: AvistaZ's, each with a `format` of AnimeZ's (every one it maps, one lower
/// case) and a `release_title` in the shapes the title rule reads: given, null, empty, blank,
/// given without a `file_name`.
fn animez_rows() -> Vec<Value> {
    let mut r = rows();
    let formats =
        ["MOVIE", "TV", "TV_SHORT", "SPECIAL", "OVA", "ONA", "MUSIC", "MANGA", "NOVEL", "ONE_SHOT", "TV", "TV"];
    for (row, f) in r.iter_mut().zip(formats) {
        row["format"] = json!(f);
    }
    r[3]["release_title"] = Value::Null;
    r[4]["release_title"] = json!("");
    r[5]["release_title"] = json!("   ");
    r[6]["file_name"] = Value::Null;
    // A type the base's parser refuses: not AnimeZ's to read.
    r[7]["type"] = json!("Anime");
    r
}

/// AvistaZ's site serving `data`, whose files need the token as its searches do (the
/// logged-out answer, 401, without it).
fn az_site(token: &str, data: &[Value]) -> Value {
    let mut s = site(token, data);
    for route in s["routes"].as_array_mut().expect("routes").iter_mut().skip(2) {
        route["needs_session"] = json!(true);
    }
    s
}

/// The site with every file's route answered by `route` (its path set per file).
fn files_answer(token: &str, route: &Value) -> Value {
    let mut s = az_site(token, &animez_rows()[..3]);
    for r in s["routes"].as_array_mut().expect("routes").iter_mut().skip(2) {
        let path = r["path"].clone();
        *r = route.clone();
        r["path"] = path;
    }
    s
}

/// A custom category's id as text, for a search's `cat` (AnimeZ's ids are words).
fn custom(tracker: &str) -> &'static str {
    Box::leak(dredgr_engine::categories::custom_id(tracker).to_string().into_boxed_str())
}

fn groups() -> Vec<Group> {
    let few = || animez_rows()[..3].to_vec();
    let mut g = vec![
        Group {
            name: "modes-tv",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokt", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Café & co +1 \"quoted\"")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Attack on Titan"), ("season", "1"), ("ep", "2")]),
                search("tv-q-ep-only", &[("t", "tvsearch"), ("q", "One Piece"), ("ep", "1071")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Show"), ("season", "0"), ("ep", "5")]),
                search("tv-season0-only", &[("t", "tvsearch"), ("q", "Show"), ("season", "0")]),
                search("tv-q-season", &[("t", "tvsearch"), ("q", "Old Show"), ("season", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Show"), ("season", "2024"), ("ep", "01/15")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt1234567"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search("tv-genre", &[("t", "tvsearch"), ("q", "Drama Show"), ("genre", "Drama")]),
            ],
        },
        Group {
            name: "modes-movie",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokm", &few()) },
                Step::Add { force: false },
                search("movie-q", &[("t", "movie"), ("q", "Your Name")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt5311514")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "372058")]),
                search("movie-genre", &[("t", "movie"), ("q", "Your Name"), ("genre", "Drama")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Manga")]),
                search("book-author", &[("t", "book"), ("q", "Some Manga"), ("author", "Someone")]),
            ],
        },
        Group {
            name: "modes-cats",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokc", &few()) },
                Step::Add { force: false },
                Step::Caps,
                search("cat-anime", &[("t", "search"), ("q", "x"), ("cat", "5070")]),
                search("cat-tv", &[("t", "search"), ("q", "x"), ("cat", "5000")]),
                search("cat-movies", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
                search("cat-movies-hd", &[("t", "search"), ("q", "x"), ("cat", "2040")]),
                search("cat-comics", &[("t", "search"), ("q", "x"), ("cat", "7030")]),
                search("cat-foreign", &[("t", "search"), ("q", "x"), ("cat", "7060")]),
                search("cat-books", &[("t", "search"), ("q", "x"), ("cat", "7000")]),
                search("cat-mixed", &[("t", "tvsearch"), ("q", "x"), ("cat", "5070,2000,7030")]),
                search("cat-custom", &[("t", "search"), ("q", "x"), ("cat", custom("MANGA"))]),
                search("cat-other", &[("t", "search"), ("q", "x"), ("cat", "8000")]),
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("limit-20", &[("t", "search"), ("q", "x"), ("limit", "20")]),
                search("limit-big", &[("t", "search"), ("q", "x"), ("limit", "100")]),
            ],
        },
        Group {
            name: "rows-all",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokr", &animez_rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("cat-anime", &[("t", "search"), ("q", "a"), ("cat", "5070")]),
                search("cat-books", &[("t", "search"), ("q", "b"), ("cat", "7000")]),
                search("cat-custom", &[("t", "search"), ("q", "c"), ("cat", custom("NOVEL"))]),
            ],
        },
        Group {
            name: "grab-expired",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokge1", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: az_site("tokge2", &few()) },
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        },
        Group {
            name: "grab-login-fails",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site("tokglf", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: {
                        let mut s = az_site("tokglf2", &few());
                        s["routes"][0] = json_route(
                            Some("POST"),
                            AUTH,
                            401,
                            &json!({"message": "Invalid username or password."}),
                            false,
                        );
                        s
                    },
                },
                Step::Grab { item: 0 },
                Step::Site { site: az_site("tokglf3", &few()) },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        },
    ];
    let files: [(&'static str, Value); 9] = [
        (
            "grab-401",
            json!({"status": 401, "content_type": "application/json", "body": json!({"message": "Unauthenticated."}).to_string(), "needs_session": true}),
        ),
        (
            "grab-412",
            json!({"status": 412, "content_type": "application/json", "body": json!({"message": "Precondition Failed."}).to_string(), "needs_session": true}),
        ),
        (
            "grab-404",
            json!({"status": 404, "content_type": "application/json", "body": json!({"message": "Not found"}).to_string(), "needs_session": true}),
        ),
        (
            "grab-429",
            json!({"status": 429, "content_type": "application/json", "headers": [["Retry-After", "300"]], "body": json!({"message": "Too Many Attempts."}).to_string(), "needs_session": true}),
        ),
        (
            "grab-500",
            json!({"status": 500, "content_type": "application/json", "body": json!({"message": "Server Error"}).to_string(), "needs_session": true}),
        ),
        (
            "grab-html",
            json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>", "needs_session": true}),
        ),
        (
            "grab-json",
            json!({"status": 200, "content_type": "application/json", "body": json!({"message": "No torrent."}).to_string(), "needs_session": true}),
        ),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000066&dn=x"]], "body": "", "needs_session": true}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": "", "needs_session": true}),
        ),
    ];
    for (name, route) in files {
        let token = format!("tok{name}");
        let mut site = files_answer(&token, &route);
        if name == "grab-redirect" {
            let moved = az_site(&token, &[])["routes"][2].clone();
            let mut moved = moved;
            moved["path"] = json!("files/moved.torrent");
            site["routes"].as_array_mut().expect("routes").push(moved);
        }
        g.push(Group {
            name,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site(&token, &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site },
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off.
    let variants: [(&'static str, &'static str, Value); 8] = [
        ("format-null", "format", Value::Null),
        ("format-unknown", "format", json!("MKV")),
        ("format-lower", "format", json!("tv")),
        ("format-number", "format", json!(1)),
        ("title-both-null", "release_title", Value::Null),
        ("release-number", "release_title", json!(5)),
        ("type-null", "type", Value::Null),
        ("category-list", "category", json!(["1"])),
    ];
    for (n, (case, field, value)) in variants.into_iter().enumerate() {
        let token = format!("tokv{n}");
        let mut r = animez_rows()[1].clone();
        r[field] = value;
        if case == "title-both-null" {
            r["file_name"] = Value::Null;
        }
        g.push(Group {
            name: case,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: az_site(&token, &few()) },
                Step::Add { force: false },
                Step::Site { site: az_site(&token, &[r, animez_rows()[0].clone()]) },
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    g.extend(super::family::base(animez_rows, az_site));
    g
}

/// What the recording shows of Prowlarr's AnimeZ (golden `native/animez.json`): the rule
/// dredgr's AnimeZ follows unless a difference is declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden() -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/animez.json", rig::pin("PROWLARR_VERSION")));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native animez`"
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

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    /// The search requests the site got for a step (the query after `torrents?`).
    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| {
                u["uri"].as_str()?.strip_prefix(&format!("/{}?", super::super::avistaz::TORRENTS)).map(str::to_string)
            })
            .collect()
    }

    /// The requests of a step as `METHOD path status`.
    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                format!(
                    "{} {} {}",
                    u["method"].as_str().unwrap_or(""),
                    u["uri"].as_str().unwrap_or("").split('?').next().unwrap_or(""),
                    u["status"]
                )
            })
            .collect()
    }

    /// AnimeZ's query: `limit`, a `format[]` per tracker category (a parent's children, in the
    /// caps' order, each once), `freeleech=1`, the base's term; no `in`, `type`, `tags` or
    /// resolution filter. What its caps lack (ids, genres, a category it has not, an offset)
    /// and every book search ask nothing; a music search is a keyword search.
    #[test]
    fn animez_asks_its_own_query() {
        let doc = golden();
        let anime = "format[]=TV&format[]=TV_SHORT&format[]=SPECIAL&format[]=OVA&format[]=ONA&format[]=MUSIC";
        let want: &[(&str, &str, Option<String>)] = &[
            ("modes-tv", "tv-q-season-ep", Some("limit=50&search=Attack+on+Titan+S01E02".into())),
            ("modes-tv", "tv-q-ep-only", Some("limit=50&search=One+Piece".into())),
            ("modes-tv", "tv-season0-only", Some("limit=50&search=Show".into())),
            ("modes-tv", "tv-daily", Some("limit=50&search=Show+2024.01.15".into())),
            ("modes-tv", "tv-imdb", None),
            ("modes-tv", "tv-tvdb", None),
            ("modes-tv", "tv-genre", None),
            ("modes-movie", "movie-q", Some("limit=50&search=Your+Name".into())),
            ("modes-movie", "movie-imdb", None),
            ("modes-movie", "movie-tmdb", None),
            ("modes-movie", "movie-genre", None),
            ("modes-movie", "music", Some("limit=50&search=Some+Album".into())),
            ("modes-movie", "book", None),
            ("modes-cats", "cat-anime", Some(format!("limit=50&{anime}&search=x"))),
            ("modes-cats", "cat-tv", Some(format!("limit=50&{anime}&search=x"))),
            ("modes-cats", "cat-movies-hd", None),
            ("modes-cats", "cat-books", Some("limit=50&format[]=MANGA&format[]=NOVEL&format[]=ONE_SHOT&search=x".into())),
            ("modes-cats", "cat-mixed", Some("limit=50&format[]=TV&format[]=TV_SHORT&format[]=MOVIE&format[]=SPECIAL&format[]=OVA&format[]=ONA&format[]=MUSIC&format[]=MANGA&search=x".into())),
            ("modes-cats", "cat-custom", Some("limit=50&format[]=MANGA&search=x".into())),
            ("modes-cats", "cat-other", None),
            ("modes-cats", "limit-offset", None),
            ("modes-cats", "limit-big", Some("limit=50&search=x".into())),
            ("freeleech", "keyword", Some("limit=50&freeleech=1&search=x".into())),
        ];
        for (g, case, query) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(asked(s), query.iter().cloned().collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
    }

    /// AnimeZ's rows: the categories of `format` (any case; null or unmapped drops the row), the
    /// title `release_title` unless null or blank, then `file_name` (both null drops the row);
    /// `type` not read. A `format` or `release_title` that is not text, or a `category` list,
    /// fails the search.
    #[test]
    fn animez_reads_format_and_release_title() {
        let doc = golden();
        let items = |g: &str, case: &str| -> Vec<(String, String)> {
            step(&doc, g, "search", Some(case))["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| (i["title"].as_str().unwrap().to_string(), i["category"].as_str().unwrap().to_string()))
                .collect()
        };
        let rows = items("rows-all", "rss");
        assert_eq!(rows.len(), 11, "{rows:?}");
        let custom = |id: &str| dredgr_engine::categories::custom_id(id);
        for (title, cats) in [
            ("Running Man E323 720p WEB-DL (release title)", format!("5070,{}", custom("TV"))),
            ("Old Show S01E01 480p", format!("5070,{}", custom("SPECIAL"))),
            ("Some Album 2020 FLAC", format!("5070,{}", custom("OVA"))),
            ("Lower Case Type 1080i", format!("5070,{}", custom("ONA"))),
            ("Upper Case Show S02 2160p (release title)", format!("5070,{}", custom("MUSIC"))),
            ("Café & <Spécial> \"Quoted\" 720p (release title)", format!("7030,{}", custom("MANGA"))),
        ] {
            assert!(rows.contains(&(title.to_string(), cats.clone())), "{title} {cats}: {rows:?}");
        }
        assert_eq!(items("format-lower", "format-lower").len(), 2);
        for case in ["format-null", "format-unknown", "title-both-null"] {
            assert_eq!(items(case, case).len(), 1, "{case}");
        }
        assert_eq!(items("type-null", "type-null").len(), 2);
        for case in ["format-number", "release-number", "category-list"] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
    }

    /// AnimeZ's file is asked with the token and JSON accepted, along a redirect too; a 401
    /// logs in again and asks once more (a second 401 fails it, 500); 412 is no cause to log in.
    /// A failed grab backs the indexer off (the next search answered 429 unasked), except a
    /// file gone (404: 410) and a login refused on the way (the next search is sent).
    #[test]
    fn animez_grabs_with_the_token() {
        let doc = golden();
        for (g, status, sent, backs_off) in [
            ("rows-all", 200, vec!["GET /rss/download/102/fakerow102.torrent 200"], false),
            (
                "grab-expired",
                200,
                vec![
                    "GET /rss/download/102/fakerow102.torrent 401",
                    "POST /api/v1/jackett/auth 200",
                    "GET /rss/download/102/fakerow102.torrent 200",
                ],
                false,
            ),
            (
                "grab-401",
                500,
                vec![
                    "GET /rss/download/102/fakerow102.torrent 401",
                    "POST /api/v1/jackett/auth 200",
                    "GET /rss/download/102/fakerow102.torrent 401",
                ],
                true,
            ),
            (
                "grab-login-fails",
                500,
                vec!["GET /rss/download/102/fakerow102.torrent 401", "POST /api/v1/jackett/auth 401"],
                false,
            ),
            ("grab-412", 500, vec!["GET /rss/download/102/fakerow102.torrent 412"], true),
            ("grab-404", 410, vec!["GET /rss/download/102/fakerow102.torrent 404"], false),
            ("grab-429", 429, vec!["GET /rss/download/102/fakerow102.torrent 429"], true),
            ("grab-500", 500, vec!["GET /rss/download/102/fakerow102.torrent 500"], true),
            ("grab-html", 500, vec!["GET /rss/download/102/fakerow102.torrent 200"], true),
            ("grab-magnet", 301, vec!["GET /rss/download/102/fakerow102.torrent 302"], false),
            (
                "grab-redirect",
                200,
                vec!["GET /rss/download/102/fakerow102.torrent 302", "GET /files/moved.torrent 200"],
                false,
            ),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(
                (grab["status"].as_u64(), requests(grab)),
                (Some(status), sent.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
                "{g}"
            );
            for u in grab["upstream"].as_array().expect("upstream").iter().filter(|u| u["method"] == "GET") {
                let headers = u["headers"].as_array().expect("headers");
                assert!(headers.iter().any(|kv| kv[0] == "accept" && kv[1] == "application/json"), "{g}");
                assert!(
                    headers
                        .iter()
                        .any(|kv| kv[0] == "authorization"
                            && kv[1].as_str().is_some_and(|v| v.starts_with("Bearer tok"))),
                    "{g}"
                );
            }
            if g != "rows-all" {
                let after = step(&doc, g, "search", Some("after"));
                assert_eq!(
                    (after["status"] == 429, after["upstream"].as_array().map(Vec::len) == Some(0)),
                    (backs_off, backs_off),
                    "{g}"
                );
            }
        }
    }
}
