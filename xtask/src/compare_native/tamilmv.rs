//! 1TamilMV: the model of its pages and the case table, recorded against Jackett only (Prowlarr
//! never had it). The site's pages are written in the shape Jackett 0.25.103's `TamilMV.cs`
//! reads (nothing was read from the site): the home page's `.banger-container` boxes, "TOP
//! RELEASES" and "RECENTLY ADDED", of links to topics from the site's root; the forum's search
//! API at `search/api/search.php`, JSON `results[]` with `tid`, `title` and `starter_role`, every
//! topic for any term (the site's search is loose; the term's words are matched by the client);
//! each topic at `index.php?/forums/topic/<tid>-<slug>/`, Invision's page: a breadcrumb to its
//! forum, the first post's `time[datetime]`, the post's headings, `.torrent` attachments
//! (`a[data-fileext=torrent]` to `attachment.php?id=<n>`) and magnets. The torrents are fake.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "tamilmv",
    implementation: "TamilMV",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const HTML: &str = "text/html; charset=UTF-8";
const JSON: &str = "application/json";
const TORRENT: &str = "application/x-bittorrent";

const ATTACHMENT: &str = "applications/core/interface/file/attachment.php";

/// The forum a topic is in: (its id and slug, its name).
const MOVIES: (&str, &str) = ("11-tamil-new-movies", "Tamil New Movies");
const SERIES: (&str, &str) = ("19-web-series", "Web Series");
const MUSIC: (&str, &str) = ("21-mp3-flac-collections", "Audio Collections");
const SONGS: (&str, &str) = ("16-video-songs", "Video Songs");

/// A torrent attachment of a post: its id, its name, the heading before it (none: the
/// attachment stands alone), and whether a magnet follows it.
#[derive(Clone)]
struct Attachment {
    id: u32,
    name: String,
    heading: Option<&'static str>,
    magnet: bool,
}

fn att(id: u32, name: &'static str) -> Attachment {
    Attachment { id, name: name.into(), heading: None, magnet: true }
}

/// A topic and its page.
#[derive(Clone)]
struct Topic {
    tid: u32,
    title: &'static str,
    forum: (&'static str, &'static str),
    /// The first post's `datetime`.
    date: &'static str,
    attachments: Vec<Attachment>,
    /// Shown in the home page's top releases (else in its recently added).
    top: bool,
}

/// A topic's slug as Invision writes it from the title (worked out by hand for the model's
/// titles: punctuation out, words joined by `-`, lower case).
fn slug(title: &str) -> String {
    let kept: String =
        title.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '-' || *c == '_').collect();
    kept.split(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
}

/// A topic's query after `index.php?`.
fn topic_query(t: &Topic) -> String {
    format!("/forums/topic/{}-{}/", t.tid, slug(t.title))
}

/// The forum's topics, newest first.
fn topics() -> Vec<Topic> {
    vec![
        Topic {
            tid: 5101,
            title: "Kaathal Kottai (2025) Tamil TRUE WEB-DL - [1080p & 720p - x264 - AAC] - 2.6GB - ESub",
            forum: MOVIES,
            date: "2026-11-30T10:00:00Z",
            attachments: vec![
                att(
                    90011,
                    "www.1TamilMV.fr - Kaathal Kottai (2025) Tamil TRUE WEB-DL - 1080p - AVC - (DD+5.1 - 640Kbps & AAC) - 2.6GB - ESub.mkv.torrent",
                ),
                att(
                    90012,
                    "www.1TamilMV.fr - Kaathal Kottai (2025) Tamil TRUE WEB-DL - 720p - x264 - AAC - 1.4GB - ESub.mkv.torrent",
                ),
                att(
                    90013,
                    "www.1TamilMV.fr - Kaathal Kottai (2025) Tamil TRUE WEB-DL - 480p - x264 - AAC - 450MB - ESub.mkv.torrent",
                ),
                Attachment {
                    id: 90014,
                    name: "www.1TamilMV.fr - Kaathal Kottai (2025) Tamil Official Trailer 1080p.mkv.torrent".into(),
                    heading: None,
                    magnet: false,
                },
            ],
            top: true,
        },
        Topic {
            tid: 5102,
            title: "Vettaiyan Returns (2025) Telugu HQ HDRip - 1080p - 4.1GB",
            forum: MOVIES,
            date: "2026-11-29T18:30:00Z",
            attachments: vec![Attachment {
                id: 90021,
                name: "Vettaiyan.Returns.mkv.torrent".into(),
                heading: Some("Vettaiyan Returns (2025) Telugu HQ HDRip - 1080p - HEVC - x265 - 4.1GB - ESub :"),
                magnet: true,
            }],
            top: false,
        },
        Topic {
            tid: 5103,
            title: "Suzhal The Vortex (2025) S02 EP (01-08) Tamil WEB-DL",
            forum: SERIES,
            date: "2026-11-28T08:00:00Z",
            attachments: vec![
                att(
                    90031,
                    "www.1TamilMV.fr - Suzhal The Vortex (2025) S02 EP (01-08) Tamil TRUE WEB-DL - 1080p - AVC - 9.8GB - ESub.torrent",
                ),
                att(
                    90032,
                    "www.1TamilMV.fr - Suzhal The Vortex (2025) S02 EP (01-08) Tamil TRUE WEB-DL - 480p - 2.2GB - ESub.torrent",
                ),
            ],
            top: true,
        },
        Topic {
            tid: 5104,
            title: "Isaignani Melodies (2025) Tamil OST FLAC",
            forum: MUSIC,
            date: "2026-11-27T12:00:00Z",
            attachments: vec![
                att(90041, "Isaignani Melodies (2025) Tamil OST - FLAC - 850MB.torrent"),
                att(90042, "Isaignani Melodies (2025) Tamil OST - 320Kbps MP3 - 120MB.torrent"),
            ],
            top: false,
        },
        Topic {
            tid: 5105,
            title: "Kaathal Kottai Full Video Collection (2025)",
            forum: SONGS,
            date: "2026-11-26T12:00:00Z",
            attachments: vec![att(90051, "Kaathal Kottai Songs Collection 1080p 1.2GB.torrent")],
            top: false,
        },
        Topic {
            tid: 5106,
            title: "Mazhavil Kaalam (2024) Malayalam 4K UHD - HDR - 2160p - 18GB",
            forum: MOVIES,
            date: "2026-11-25T06:15:00+05:30",
            attachments: vec![att(
                90061,
                "www.1TamilMV.fr - Mazhavil Kaalam (2024) Malayalam 4K UHD - HEVC - HDR - 2160p - 18GB.mkv.torrent",
            )],
            top: false,
        },
    ]
}

/// A topic of a TV season's episodes, named `S02E03` (Jackett files them under movies).
fn episodes_topic() -> Topic {
    Topic {
        tid: 5201,
        title: "Inspector Rishi (2025) S01 Tamil WEB-DL",
        forum: SERIES,
        date: "2026-11-30T09:00:00Z",
        attachments: vec![
            att(92011, "Inspector Rishi (2025) S01E03 Tamil WEB-DL 1080p 1.1GB.mkv.torrent"),
            att(92012, "Inspector Rishi (2025) S01E04 Tamil WEB-DL 720p 600MB.mkv.torrent"),
        ],
        top: true,
    }
}

/// A topic with two attachments and one magnet.
fn magnets_topic() -> Topic {
    Topic {
        tid: 5301,
        title: "Nila Kaigal (2025) Tamil HDRip",
        forum: MOVIES,
        date: "2026-11-30T07:00:00Z",
        attachments: vec![
            att(93011, "Nila Kaigal (2025) Tamil HDRip 1080p 2GB.mkv.torrent"),
            Attachment {
                id: 93012,
                name: "Nila Kaigal (2025) Tamil HDRip 720p 1GB.mkv.torrent".into(),
                heading: None,
                magnet: false,
            },
        ],
        top: true,
    }
}

/// `n` topics of one movie each, for the cap on the topics read.
fn many_topics(n: u32) -> Vec<Topic> {
    const NAMES: [&str; 25] = [
        "Aadhi",
        "Bhoomi",
        "Chandra",
        "Deepam",
        "Ezhil",
        "Gaganam",
        "Hridayam",
        "Ilavarasi",
        "Jothi",
        "Kalai",
        "Laya",
        "Megham",
        "Nadhi",
        "Oviyam",
        "Pournami",
        "Raagam",
        "Sangamam",
        "Thendral",
        "Uyire",
        "Vaanam",
        "Yaazh",
        "Azhagi",
        "Bhairavi",
        "Chithirai",
        "Dhwani",
    ];
    (0..n)
        .map(|i| Topic {
            tid: 6001 + i,
            title: NAMES[i as usize],
            forum: MOVIES,
            date: [
                "2026-11-30T23:00:00Z",
                "2026-11-30T22:00:00Z",
                "2026-11-30T21:00:00Z",
                "2026-11-30T20:00:00Z",
                "2026-11-30T19:00:00Z",
            ][(i % 5) as usize],
            attachments: vec![Attachment {
                id: 96001 + i,
                name: format!("{} (2025) Tamil HDRip 1080p 1.5GB.mkv.torrent", NAMES[i as usize]),
                heading: None,
                magnet: true,
            }],
            top: false,
        })
        .collect()
}

/// The info hash of attachment `id`'s magnet: 40 hex digits made of the id.
fn hash(id: u32) -> String {
    format!("{id:08x}").repeat(5)
}

fn topic_page(t: &Topic) -> String {
    let mut post = String::new();
    for a in &t.attachments {
        post.push_str("<p>");
        if let Some(h) = a.heading {
            post.push_str(&format!(
                "<strong><span style=\"font-size:18px;\">{}</span></strong><br>\n",
                h.replace('&', "&amp;")
            ));
        }
        post.push_str(&format!(
            "<a class=\"ipsAttachLink\" data-fileext=\"torrent\" href=\"/{ATTACHMENT}?id={}\" rel=\"\">{}</a><br>\n",
            a.id,
            a.name.replace('&', "&amp;")
        ));
        if a.magnet {
            post.push_str(&format!("<a href=\"magnet:?xt=urn:btih:{}&amp;dn=x&amp;tr=udp%3A%2F%2Ftracker.test%3A80\" rel=\"external nofollow\"><img alt=\"\" src=\"/magnet.png\"> MAGNET</a>\n", hash(a.id).to_uppercase()));
        }
        post.push_str("</p>\n");
    }
    format!(
        "<!DOCTYPE html>\n<html><head><title>{title} - {forum} - 1TamilMV</title></head><body>\n\
         <nav class=\"ipsBreadcrumb\" data-role=\"breadcrumbList\"><ul><li><a href=\"/\">Home</a></li><li><a href=\"/index.php?/forums/forum/{fid}/\">{forum}</a></li></ul></nav>\n\
         <h1 class=\"ipsType_pageTitle\">{title}</h1>\n<article class=\"cPost\"><div class=\"ipsComment_meta\"><time datetime=\"{date}\" title=\"{date}\">Posted</time></div>\n\
         <div class=\"cPost_contentWrap\"><div data-role=\"commentContent\" class=\"ipsType_richText\">\n{post}</div></div></article>\n\
         <article class=\"cPost\"><time datetime=\"2026-12-01T00:00:00Z\">Reply</time><div data-role=\"commentContent\"><p>Thanks!</p></div></article>\n</body></html>\n",
        title = t.title.replace('&', "&amp;"),
        forum = t.forum.1,
        fid = t.forum.0,
        date = t.date,
    )
}

/// The home page: the top releases' box, then the recently added; a forum's own page (id under
/// 1000) and a watch-online topic too, which hold no releases.
fn home_page(topics: &[Topic]) -> String {
    let link = |t: &Topic| {
        format!(
            "<li><a href=\"/index.php?/forums/topic/{}-{}/\">{}</a></li>\n",
            t.tid,
            slug(t.title),
            t.title.replace('&', "&amp;")
        )
    };
    let top: String = topics.iter().filter(|t| t.top).map(link).collect();
    let recent: String = topics.iter().filter(|t| !t.top).map(link).collect();
    format!(
        "<!DOCTYPE html>\n<html><head><title>1TamilMV</title></head><body>\n\
         <div class=\"banger-container\"><div class=\"banger-header\">Recently Added</div><ul>\n{recent}\
         <li><a href=\"/index.php?/forums/topic/7001-watch-kaathal-kottai-online/\">Watch online</a></li>\n</ul></div>\n\
         <div class=\"banger-container\"><div class=\"banger-header\">Top Releases This Week</div><ul>\n{top}\
         <li><a href=\"/index.php?/forums/topic/120-forum-rules/\">Rules</a></li>\n</ul></div>\n</body></html>\n"
    )
}

/// The search API's answer: every topic (for any term), with an answer without a starter and
/// one of a trailer, which are left out.
fn api_answer(topics: &[Topic]) -> String {
    let mut results: Vec<Value> = topics
        .iter()
        .map(|t| json!({"tid": t.tid, "title": t.title, "starter_role": "Uploader", "forum": t.forum.1}))
        .collect();
    results.push(json!({"tid": 5199, "title": "Kaathal Kottai Discussion", "starter_role": null}));
    results.push(
        json!({"tid": 5198, "title": "Kaathal Kottai (2025) Tamil Official Trailer", "starter_role": "Uploader"}),
    );
    json!({"results": results, "total": results.len(), "page": 1}).to_string()
}

/// A fake torrent file (bencoded) of `name`.
fn torrent_body(name: &str) -> String {
    let announce = "http://tracker.test/announce";
    format!(
        "d8:announce{}:{announce}4:infod6:lengthi1024e4:name{}:{name}12:piece lengthi16384e6:pieces20:{}ee",
        announce.len(),
        name.len(),
        "a".repeat(20)
    )
}

fn route(path: &str, query: Option<&str>, status: u16, content_type: &str, body: String) -> Value {
    let mut r = json!({"method": "GET", "path": path, "status": status, "content_type": content_type, "body": body});
    if let Some(q) = query {
        r["query"] = json!(q);
    }
    r
}

const NOT_FOUND: &str = "<!DOCTYPE html>\n<html><head><title>404</title></head><body><h1>Sorry, we could not find that!</h1></body></html>\n";

const API: &str = "search/api/search.php";

/// The site of `topics`: the home page, the search API, each topic's page and attachment;
/// `overrides` before them, every other path a 404 page. `home` topics are on the home page,
/// all of them in the search API's answers.
fn site_of(topics: &[Topic], home: &[Topic], overrides: Vec<Value>) -> Value {
    let mut routes = overrides;
    routes.push(route("", None, 200, HTML, home_page(home)));
    routes.push(route(API, None, 200, JSON, api_answer(topics)));
    for t in topics.iter().chain(home) {
        routes.push(route("index.php", Some(&topic_query(t)), 200, HTML, topic_page(t)));
        for a in &t.attachments {
            routes.push(route(
                ATTACHMENT,
                Some(&format!("id={}", a.id)),
                200,
                TORRENT,
                torrent_body(&format!("{}", a.id)),
            ));
        }
    }
    json!({"kind": "json", "total": 0, "routes": routes, "fallback": {"status": 404, "content_type": HTML, "body": NOT_FOUND}})
}

fn site(topics: &[Topic]) -> Value {
    site_of(topics, topics, Vec::new())
}

fn settings(strip: bool, filter: bool) -> Vec<(&'static str, Value)> {
    vec![("stripPrefix", json!(strip)), ("filterSamples", json!(filter))]
}

fn variant(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: settings(true, true), steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&topics()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: settings(true, true), steps: all }
}

fn groups() -> Vec<Group> {
    let latest = || search("rss", &[("t", "search")]);
    let keyword = || search("keyword", &[("t", "search"), ("q", "Kaathal Kottai")]);
    let all = topics();
    let error = || "<html><body>Internal Server Error</body></html>".to_string();
    // Off the home page: Jackett keeps a topic's releases a day once read, and its add reads the
    // home page's.
    let (home, search_only) = (all[..5].to_vec(), all[5].clone());
    let failing = |status: u16| {
        let body = if status == 404 { NOT_FOUND.to_string() } else { error() };
        site_of(&all, &home, vec![route("index.php", Some(&topic_query(&search_only)), status, HTML, body)])
    };
    vec![
        variant(
            "modes",
            site(&all),
            vec![
                Step::Caps,
                Step::Test,
                keyword(),
                search("q-year", &[("t", "search"), ("q", "Kaathal Kottai 2025")]),
                search("q-special", &[("t", "search"), ("q", "Kaathal: Kottai!")]),
                search("q-none", &[("t", "search"), ("q", "Kaathal Kottai 2019")]),
                search("q-malayalam", &[("t", "search"), ("q", "Mazhavil Kaalam")]),
                search("movie", &[("t", "movie"), ("q", "Vettaiyan Returns")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Suzhal The Vortex")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Suzhal The Vortex"), ("season", "2")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Suzhal The Vortex"), ("season", "2"), ("ep", "3")]),
                search("music", &[("t", "music"), ("q", "Isaignani Melodies")]),
                search("limit", &[("t", "search"), ("q", "Kaathal Kottai"), ("limit", "2")]),
            ],
        ),
        variant(
            "newest",
            site(&all),
            vec![latest(), search("tv-rss", &[("t", "tvsearch")]), search("movie-rss", &[("t", "movie")])],
        ),
        variant(
            "cats",
            site(&all),
            vec![
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("movies-uhd", &[("t", "search"), ("cat", "2045")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("lossless", &[("t", "search"), ("cat", "3020")]),
            ],
        ),
        Group { settings: settings(false, false), ..variant("settings-off", site(&all), vec![latest(), keyword()]) },
        variant(
            "episodes",
            site(&[episodes_topic()]),
            vec![
                latest(),
                search("tv", &[("t", "tvsearch"), ("cat", "5000")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Inspector Rishi"), ("season", "1"), ("ep", "3")]),
            ],
        ),
        variant("magnets", site(&[magnets_topic()]), vec![latest()]),
        variant(
            "many",
            site(&many_topics(24)),
            vec![latest(), search("keyword", &[("t", "search"), ("q", "Tamil 1080p")])],
        ),
        variant("grabs", site(&all), vec![latest(), Step::Grab { item: 0 }, Step::Grab { item: 4 }]),
        turned(
            "grab-404",
            site_of(&all, &all, vec![route(ATTACHMENT, Some("id=90011"), 404, HTML, NOT_FOUND.into())]),
            vec![latest(), Step::Grab { item: 0 }],
        ),
        variant("topic-500", failing(500), vec![search("keyword", &[("t", "search"), ("q", "Tamil")])]),
        variant("topic-404", failing(404), vec![search("keyword", &[("t", "search"), ("q", "Tamil")])]),
        variant(
            "topic-moved",
            site_of(
                &all,
                &home,
                vec![
                    json!({"method": "GET", "path": "index.php", "query": topic_query(&search_only), "status": 301, "content_type": HTML, "headers": [["Location", "/index.php?/forums/topic/5106-mazhavil-kaalam-2024-malayalam/"]], "body": ""}),
                    route(
                        "index.php",
                        Some("/forums/topic/5106-mazhavil-kaalam-2024-malayalam/"),
                        200,
                        HTML,
                        topic_page(&search_only),
                    ),
                ],
            ),
            vec![search("keyword", &[("t", "search"), ("q", "Mazhavil")])],
        ),
        turned("search-500", site_of(&all, &all, vec![route(API, None, 500, HTML, error())]), vec![keyword()]),
        turned(
            "search-other",
            site_of(
                &all,
                &all,
                vec![route(
                    API,
                    None,
                    200,
                    HTML,
                    "<!DOCTYPE html>\n<html><body><p>Maintenance</p></body></html>\n".into(),
                )],
            ),
            vec![keyword()],
        ),
        turned("home-500", site_of(&all, &all, vec![route("", None, 500, HTML, error())]), vec![latest()]),
        turned("search-none", site_of(&[], &all, Vec::new()), vec![keyword()]),
        variant("add-empty", site(&[]), Vec::new()),
    ]
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
