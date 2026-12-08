//! Headphones VIP: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Headphones/` speaks it: a private Usenet indexer for music with a Newznab
//! API behind HTTP Basic credentials (the user's username and password) and a fixed application
//! key, Headphones' own (not the user's). A search is `GET
//! <base>api?t=search&extended=1[&cat=..]&apikey=<app key>[&q=..][&limit=..][&offset=..]` answered
//! with a Newznab RSS feed; a release's file is the item's enclosure, fetched with the credentials.
//! The site was not visited: its feed is assumed to be a Newznab server's (newznab-tmux's shape:
//! `newznab:attr` size, category, usenetdate, grabs, files; the guid a permalink to its details
//! page).

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "headphones",
    implementation: "Headphones",
    groups,
    clocked,
    request_headers: &["accept", "authorization"],
    preset: None,
    api_host: false,
};

/// Headphones' public application key, as Prowlarr sends it (`dredgr_native::headphones::APP_KEY`,
/// the test below holds them equal): named in the goldens (`APP_KEYS`).
pub(super) const APP_KEY: &str = "964d601959918a578a670984bdee9357";

const RSS: &str = "application/rss+xml; charset=utf-8";
const XML: &str = "text/xml; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const NZB: &str = "application/x-nzb";

const USER: &str = "dredgr";
const PASS: &str = "hp-pass-0123";

fn creds() -> Vec<(&'static str, Value)> {
    vec![("username", json!(USER)), ("password", json!(PASS))]
}

/// One item of a feed: the usual Newznab server's (`{BASE}` the site's address).
fn item(id: u32, title: &str, date: &str, size: u64, cats: &[&str]) -> String {
    let cats: String = cats.iter().map(|c| format!("<newznab:attr name=\"category\" value=\"{c}\"/>")).collect();
    format!(
        "<item><title>{title}</title><guid isPermaLink=\"true\">{{BASE}}details/{id}</guid><link>{{BASE}}getnzb/{id}.nzb</link><comments>{{BASE}}details/{id}#comments</comments><pubDate>{date}</pubDate><category>Audio &gt; Lossless</category><description>{title}</description><enclosure url=\"{{BASE}}getnzb/{id}.nzb\" length=\"{size}\" type=\"application/x-nzb\"/>{cats}<newznab:attr name=\"size\" value=\"{size}\"/><newznab:attr name=\"files\" value=\"12\"/><newznab:attr name=\"grabs\" value=\"{id}\"/><newznab:attr name=\"poster\" value=\"poster@example.invalid\"/><newznab:attr name=\"group\" value=\"alt.binaries.sounds.flac\"/><newznab:attr name=\"usenetdate\" value=\"{date}\"/></item>"
    )
}

/// The items most groups are served: a lossless album, an MP3 one, a plain audio one, the
/// newest not first.
fn items() -> Vec<String> {
    vec![
        item(
            1001,
            "Some.Artist-Some.Album-2023-FLAC",
            "Tue, 02 Jan 2024 03:04:05 +0000",
            412_000_000,
            &["3000", "3040"],
        ),
        item(
            1002,
            "Other Artist - Other Album (2024) [MP3 320]",
            "Fri, 22 Mar 2024 17:01:23 +0000",
            120_000_000,
            &["3000", "3010"],
        ),
        item(1003, "Third.Artist-Live.Set-WEB-2019", "Sun, 12 May 2024 10:00:00 +0000", 90_000_000, &["3000"]),
    ]
}

fn feed(items: &[String]) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"><channel><atom:link href=\"{{BASE}}api\" rel=\"self\" type=\"application/rss+xml\"/><title>Headphones VIP</title><description>Headphones VIP Feed</description><link>{{BASE}}</link><language>en-gb</language><newznab:response offset=\"0\" total=\"{}\"/>{}</channel></rss>\n",
        items.len(),
        items.concat()
    )
}

fn nzb(subject: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n <head><meta type=\"title\">x</meta></head>\n <file poster=\"poster@example.invalid\" date=\"1711126883\" subject=\"{subject}\">\n  <groups><group>alt.binaries.sounds.flac</group></groups>\n  <segments><segment bytes=\"768000\" number=\"1\">part1of1.abc@news.example.invalid</segment></segments>\n </file>\n</nzb>\n"
    )
}

/// The API's route answered `status` with `body` (any query).
fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    vec![json!({"method": "GET", "path": "api", "status": status, "content_type": content_type, "body": body})]
}

fn file_route(id: u32, status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": format!("getnzb/{id}.nzb"), "status": status, "content_type": content_type, "body": body})
}

/// The site with `api` the answer to every search, `files` asked before the plain files of the
/// items 1001 to 1010, and its home page.
fn site_files(api: Vec<Value>, files: Vec<Value>) -> Value {
    let mut routes = files;
    routes.extend(api);
    for id in 1001..=1010 {
        routes.push(file_route(id, 200, NZB, &nzb(&format!("file {id}"))));
    }
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": "<html><body>Headphones VIP</body></html>"}));
    json!({"kind": "json", "total": 0, "routes": routes})
}

fn site_with(api: Vec<Value>) -> Value {
    site_files(api, Vec::new())
}

fn site(items: &[String]) -> Value {
    site_with(api_route(200, RSS, &feed(items)))
}

/// Items in the shapes Prowlarr's reader meets, one answer: which it keeps and how it reads
/// them (each an id of its own from 2001).
fn shapes() -> Vec<String> {
    let d = "Mon, 01 Apr 2024 12:00:00 +0000";
    let plain = |id: u32, title: &str| item(id, title, d, 1_000_000, &["3000"]);
    vec![
        plain(2001, "Plain Title"),
        plain(2002, "Tom &amp; Jerry &lt;3&gt; [z] 100%"),
        plain(2003, "Caf\u{e9} \u{9032}\u{6483}"),
        plain(2004, "  Padded Title  "),
        plain(2005, "Nbsp&nbsp;Title"),
        plain(2006, "<![CDATA[Cdata & Title]]>"),
        item(2007, "Cat Mp3", d, 1, &["3010"]),
        item(2010, "Cat Text", d, 1, &["abc"]),
        item(2011, "Cat None", d, 1, &[]),
        item(2012, "Cat Custom", d, 1, &["100001"]),
        item(2014, "Cat Padded", d, 1, &[" 3010 "]),
        plain(2015, "Size Enclosure")
            .replace("<newznab:attr name=\"size\" value=\"1000000\"/>", "")
            .replace("length=\"1000000\"", "length=\"5555\""),
        plain(2016, "Size None")
            .replace("<newznab:attr name=\"size\" value=\"1000000\"/>", "")
            .replace(" length=\"1000000\"", ""),
        plain(2017, "Size Text")
            .replace("<newznab:attr name=\"size\" value=\"1000000\"/>", "<newznab:attr name=\"size\" value=\"big\"/>"),
        plain(2018, "Usenetdate Differs").replace(
            "<newznab:attr name=\"usenetdate\" value=\"Mon, 01 Apr 2024 12:00:00 +0000\"/>",
            "<newznab:attr name=\"usenetdate\" value=\"Sat, 30 Mar 2024 08:00:00 +0000\"/>",
        ),
        plain(2019, "Usenetdate Missing")
            .replace("<newznab:attr name=\"usenetdate\" value=\"Mon, 01 Apr 2024 12:00:00 +0000\"/>", ""),
        plain(2021, "Guid Text").replace(
            "<guid isPermaLink=\"true\">{BASE}details/2021</guid>",
            "<guid isPermaLink=\"false\">abc-2021</guid>",
        ),
        // The enclosure's link differs from the item's: the enclosure's is the file.
        plain(2022, "Link Differs").replace("<link>{BASE}getnzb/2022.nzb</link>", "<link>{BASE}other/2022</link>"),
        plain(2023, "Enclosure Missing")
            .replace("<enclosure url=\"{BASE}getnzb/2023.nzb\" length=\"1000000\" type=\"application/x-nzb\"/>", ""),
        plain(2025, "Enclosure Untyped").replace(" type=\"application/x-nzb\"", ""),
        plain(2026, "Enclosure Relative").replace("url=\"{BASE}getnzb/2026.nzb\"", "url=\"/getnzb/2026.nzb\""),
        plain(2027, "Comments Missing").replace("<comments>{BASE}details/2027#comments</comments>", ""),
        plain(2028, "Grabs Text")
            .replace("<newznab:attr name=\"grabs\" value=\"2028\"/>", "<newznab:attr name=\"grabs\" value=\"many\"/>"),
        plain(2029, "Files Missing").replace("<newznab:attr name=\"files\" value=\"12\"/>", ""),
        plain(2030, "Imdb Set").replace(
            "<newznab:attr name=\"files\" value=\"12\"/>",
            "<newznab:attr name=\"files\" value=\"12\"/><newznab:attr name=\"imdb\" value=\"0133093\"/>",
        ),
        plain(2032, "Attr Upper")
            .replace("name=\"category\"", "name=\"CATEGORY\"")
            .replace("name=\"size\"", "name=\"Size\""),
        plain(2033, "Date Zulu").replace("Mon, 01 Apr 2024 12:00:00 +0000", "Mon, 01 Apr 2024 12:00:00 GMT"),
        plain(2034, "Date Iso").replace("Mon, 01 Apr 2024 12:00:00 +0000", "2024-04-01T12:00:00Z"),
        plain(2035, "Title Missing").replace("<title>Title Missing</title>", ""),
        plain(2036, "").replace("<title></title>", "<title> </title>"),
        plain(2037, "Description Html").replace(
            "<description>Description Html</description>",
            "<description>&lt;b&gt;bold&lt;/b&gt;</description>",
        ),
        plain(2039, "Guid Twice").replace("{BASE}details/2039</guid>", "{BASE}details/2001</guid>"),
    ]
}

/// Items read otherwise than Prowlarr's on purpose, each case a group of its own: (group, items).
fn declared_shapes() -> Vec<(&'static str, Vec<String>)> {
    let d = "Mon, 01 Apr 2024 12:00:00 +0000";
    let plain = |id: u32, title: &str| item(id, title, d, 1_000_000, &["3000"]);
    vec![
        ("title-astral", vec![plain(2003, "Caf\u{e9} \u{9032}\u{6483} \u{1f600}")]),
        // Standard categories Prowlarr does not map.
        ("cats-standard", vec![item(2008, "Cat Unmapped Audio", d, 1, &["3020"]), item(2009, "Cat Movies", d, 1, &["2000"])]),
        // No guid: Prowlarr's own, random.
        ("guid-missing", vec![plain(2020, "Guid Missing").replace("<guid isPermaLink=\"true\">{BASE}details/2020</guid>", "")]),
        // Generic Newznab's reading: a category twice, a list of languages, other ids.
        ("cat-twice", vec![item(2013, "Cat Twice", d, 1, &["3040", "3040"])]),
        ("lang-list", vec![plain(2031, "Lang Attr").replace("<newznab:attr name=\"files\" value=\"12\"/>", "<newznab:attr name=\"files\" value=\"12\"/><newznab:attr name=\"language\" value=\"English, German\"/>")]),
        ("other-attrs", vec![plain(2038, "Tvdb Attr").replace("<newznab:attr name=\"files\" value=\"12\"/>", "<newznab:attr name=\"files\" value=\"12\"/><newznab:attr name=\"tvdbid\" value=\"81189\"/><newznab:attr name=\"coverurl\" value=\"{BASE}covers/2038.jpg\"/>")]),
        // An enclosure that says it is not an nzb, in a feed of nzbs (a feed of torrents only is
        // answered empty).
        ("enclosure-torrent", vec![plain(2001, "Plain Title"), plain(2024, "Enclosure Torrent").replace("type=\"application/x-nzb\"", "type=\"application/x-bittorrent\"")]),
    ]
}

fn groups() -> Vec<Group> {
    let few = items;
    let mut g = vec![
        // Only a basic search and music's term are asked.
        Group {
            name: "modes-a",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                search(
                    "q-special",
                    &[
                        ("t", "search"),
                        ("q", "Caf\u{e9} & co +1 \"quoted\" a\u{2019}b\u{2013}c 100% (x) [y] <z> \\ / #h ?q=1"),
                    ],
                ),
                search("q-plus", &[("t", "search"), ("q", "AC+DC")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-blank", &[("t", "search"), ("q", "   ")]),
                search("q-cjk", &[("t", "search"), ("q", "\u{65e5}\u{672c}\u{8a9e}")]),
                search("q-dash", &[("t", "search"), ("q", "Re\u{2014}Zero \u{b4}s \u{2018}q\u{2019}")]),
                search("q-accent", &[("t", "search"), ("q", "e\u{301}a")]),
                search("q-minus", &[("t", "search"), ("q", "Artist -Live")]),
            ],
        },
        Group {
            name: "modes-music",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("music-artist-album", &[("t", "music"), ("artist", "Some Artist"), ("album", "Some Album")]),
                search("music-q-artist", &[("t", "music"), ("q", "Live"), ("artist", "Some Artist")]),
                search("music-year", &[("t", "music"), ("q", "Some Album"), ("year", "2023")]),
                search("music-label", &[("t", "music"), ("q", "Some Album"), ("label", "Some Label")]),
            ],
        },
        Group {
            name: "modes-other",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        // The three mapped categories are asked as written.
        Group {
            name: "cats",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("q", "Album"), ("cat", "3000")]),
                search("lossless", &[("t", "search"), ("q", "Album"), ("cat", "3040")]),
                search("two", &[("t", "search"), ("q", "Album"), ("cat", "3010,3040")]),
                search("twice", &[("t", "search"), ("q", "Album"), ("cat", "3010,3010")]),
                search("unmapped-audio", &[("t", "search"), ("q", "Album"), ("cat", "3020")]),
                search("movies", &[("t", "search"), ("q", "Album"), ("cat", "2000")]),
                search("mixed", &[("t", "search"), ("q", "Album"), ("cat", "2000,3010")]),
                search("custom", &[("t", "search"), ("q", "Album"), ("cat", "100001")]),
                search("music-cat", &[("t", "music"), ("q", "Album"), ("cat", "3040")]),
                search("rss-cat", &[("t", "search"), ("cat", "3010")]),
            ],
        },
        // The app's limit and offset are passed on.
        Group {
            name: "paging",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit", &[("t", "search"), ("q", "Album"), ("limit", "2")]),
                search("offset", &[("t", "search"), ("q", "Album"), ("offset", "3")]),
                search("limit-offset", &[("t", "search"), ("q", "Album"), ("limit", "50"), ("offset", "100")]),
                search("limit-big", &[("t", "search"), ("q", "Album"), ("limit", "1000")]),
                search("limit-zero", &[("t", "search"), ("q", "Album"), ("limit", "0")]),
                search("offset-zero", &[("t", "search"), ("q", "Album"), ("offset", "0")]),
                search("rss-offset", &[("t", "search"), ("offset", "200")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Album")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                Step::Test,
                Step::Stored,
            ],
        },
        Group {
            name: "shapes",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&shapes()) },
                search("keyword", &[("t", "search"), ("q", "Album")]),
            ],
        },
        Group {
            name: "creds-odd",
            settings: vec![("username", json!(" dredgr user ")), ("password", json!("p\u{e4}ss:w\u{20ac}rd \u{65e5}"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Album")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "creds-none",
            settings: Vec::new(),
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "creds-blank",
            settings: vec![("username", json!("  ")), ("password", json!(" "))],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "add-empty",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&[]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Album")]),
            ],
        },
        Group {
            name: "add-401",
            settings: creds(),
            steps: vec![
                Step::Site { site: site_with(api_route(401, HTML, "<html>Unauthorized</html>")) },
                Step::Add { force: false },
            ],
        },
        Group {
            name: "add-auth-error",
            settings: creds(),
            steps: vec![
                Step::Site {
                    site: site_with(api_route(
                        200,
                        XML,
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"100\" description=\"Incorrect user credentials\"/>",
                    )),
                },
                Step::Add { force: false },
            ],
        },
    ];
    for (name, shaped) in declared_shapes() {
        g.push(Group {
            name,
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&shaped) },
                search("keyword", &[("t", "search"), ("q", "Album")]),
            ],
        });
    }
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off.
    let one = || feed(&items()[..1]);
    let error = |code: &str, description: &str| {
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"{code}\" description=\"{description}\"/>")
    };
    let failing: Vec<(&'static str, Vec<Value>)> = vec![
        ("e400", api_route(400, HTML, "<html>Bad request</html>")),
        ("e401", api_route(401, HTML, "<html>Unauthorized</html>")),
        ("e403", api_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", api_route(404, HTML, "<html>Not found</html>")),
        ("e429", api_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", api_route(500, HTML, "<html>Server Error</html>")),
        ("e503", api_route(503, HTML, "<html>Service unavailable</html>")),
        ("e500-xml-error", api_route(500, XML, &error("300", "Internal error"))),
        ("e401-xml-error", api_route(401, XML, &error("100", "Incorrect user credentials"))),
        ("e403-xml-feed", api_route(403, RSS, &one())),
        ("e204", api_route(204, RSS, "")),
        (
            "redirect-away",
            vec![
                json!({"method": "GET", "path": "api", "status": 302, "content_type": HTML, "headers": [["Location", "/moved"]], "body": ""}),
            ],
        ),
        ("error-100", api_route(200, XML, &error("100", "Incorrect user credentials"))),
        ("error-101", api_route(200, XML, &error("101", "Account suspended"))),
        ("error-200", api_route(200, XML, &error("200", "Missing parameter"))),
        ("error-201", api_route(200, XML, &error("201", "Incorrect parameter"))),
        ("error-apikey", api_route(200, XML, &error("202", "Wrong apikey"))),
        ("error-limit", api_route(200, XML, &error("500", "Request limit reached"))),
        ("error-900", api_route(200, XML, &error("900", "Unknown error"))),
        ("error-text-code", api_route(200, XML, &error("abc", "Odd error"))),
        ("error-no-description", api_route(200, XML, "<?xml version=\"1.0\"?><error code=\"300\"/>")),
        (
            "error-nested",
            api_route(
                200,
                RSS,
                &one().replace("<channel>", "<channel><error code=\"300\" description=\"Nested error\"/>"),
            ),
        ),
        ("feed-as-html", api_route(200, HTML, &one())),
        ("feed-text-xml", api_route(200, XML, &one())),
        ("feed-no-type", api_route(200, "", &one())),
        (
            "html-page",
            api_route(
                200,
                HTML,
                "<!DOCTYPE html><html><head><title>Login</title></head><body><form>Login</form></body></html>",
            ),
        ),
        ("empty-body", api_route(200, RSS, "")),
        ("not-xml", api_route(200, RSS, "{\"error\":\"json\"}")),
        ("truncated", api_route(200, RSS, &one()[..200])),
        ("bom", api_route(200, RSS, &format!("\u{feff}{}", one()))),
        ("no-channel", api_route(200, RSS, "<?xml version=\"1.0\"?><rss version=\"2.0\"></rss>")),
        (
            "atom",
            api_route(
                200,
                RSS,
                "<?xml version=\"1.0\"?><feed xmlns=\"http://www.w3.org/2005/Atom\"><title>x</title></feed>",
            ),
        ),
        ("no-items", api_route(200, RSS, &feed(&[]))),
        (
            "date-missing",
            api_route(
                200,
                RSS,
                &feed(&[
                    items()[0].replace("<pubDate>Tue, 02 Jan 2024 03:04:05 +0000</pubDate>", ""),
                    items()[1].clone(),
                ]),
            ),
        ),
        (
            "date-bad",
            api_route(
                200,
                RSS,
                &feed(&[
                    items()[0]
                        .replace("<pubDate>Tue, 02 Jan 2024 03:04:05 +0000</pubDate>", "<pubDate>not a date</pubDate>")
                        .replace("<newznab:attr name=\"usenetdate\" value=\"Tue, 02 Jan 2024 03:04:05 +0000\"/>", ""),
                    items()[1].clone(),
                ]),
            ),
        ),
        (
            "usenetdate-bad",
            api_route(
                200,
                RSS,
                &feed(&[
                    items()[1].clone(),
                    items()[0].replace(
                        "<newznab:attr name=\"usenetdate\" value=\"Tue, 02 Jan 2024 03:04:05 +0000\"/>",
                        "<newznab:attr name=\"usenetdate\" value=\"yesterday\"/>",
                    ),
                ]),
            ),
        ),
        ("all-torrents", api_route(200, RSS, &feed(&items()).replace("application/x-nzb", "application/x-bittorrent"))),
        (
            "all-other-type",
            api_route(200, RSS, &feed(&items()).replace("application/x-nzb", "application/octet-stream")),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect-") {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "moved", "status": 200, "content_type": RSS, "body": feed(&items()[..2])}));
        }
        g.push(Group {
            name,
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Album")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Album")]),
            ],
        });
    }
    // The first item's file answered otherwise: what Prowlarr serves, whether it backs off.
    let grabs: Vec<(&'static str, Value)> = vec![
        ("grab-html", file_route(1001, 200, HTML, "<html><body>Please log in</body></html>")),
        ("grab-empty", file_route(1001, 200, NZB, "")),
        (
            "grab-no-files",
            file_route(
                1001,
                200,
                NZB,
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\"></nzb>\n",
            ),
        ),
        ("grab-bad-xml", file_route(1001, 200, NZB, "<?xml version=\"1.0\"?><nzb><file subject=\"x\">")),
        (
            "grab-rss-root",
            file_route(1001, 200, NZB, "<?xml version=\"1.0\"?><rss><channel><file subject=\"x\"/></channel></rss>"),
        ),
        (
            "grab-no-ns",
            file_route(
                1001,
                200,
                NZB,
                "<?xml version=\"1.0\"?><nzb><file subject=\"x\"><groups><group>a.b</group></groups><segments><segment bytes=\"1\" number=\"1\">a@b</segment></segments></file></nzb>",
            ),
        ),
        (
            "grab-error-xml",
            file_route(
                1001,
                200,
                XML,
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"300\" description=\"No such NZB\"/>",
            ),
        ),
        ("grab-plain-type", file_route(1001, 200, "text/plain", &nzb("plain typed"))),
        ("grab-401", file_route(1001, 401, HTML, "<html>Unauthorized</html>")),
        ("grab-404", file_route(1001, 404, HTML, "<html>Not found</html>")),
        ("grab-429", file_route(1001, 429, HTML, "<html>Too many requests</html>")),
        ("grab-500", file_route(1001, 500, HTML, "<html>Server Error</html>")),
        (
            "grab-redirect",
            json!({"method": "GET", "path": "getnzb/1001.nzb", "status": 302, "content_type": HTML, "headers": [["Location", "/files/1001.nzb"]], "body": ""}),
        ),
    ];
    for (name, route) in grabs {
        let mut extra = vec![route];
        if name == "grab-redirect" {
            extra.push(json!({"method": "GET", "path": "files/1001.nzb", "status": 200, "content_type": NZB, "body": nzb("redirected")}));
        }
        g.push(Group {
            name,
            settings: creds(),
            steps: vec![
                Step::Site { site: site_files(api_route(200, RSS, &feed(&items()[..1])), extra) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Album")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Album")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Album")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = api_route(status, HTML, body);
        if let Some(after) = retry_after {
            for route in &mut r {
                route["headers"] = json!([["Retry-After", after]]);
            }
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: creds(),
        steps: vec![
            Step::Site { site: site(&items()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Site { site: site(&items()) },
            Step::Past,
            q("after"),
        ],
    };
    let error = |code: &str, description: &str| {
        site_with(api_route(
            200,
            XML,
            &format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"{code}\" description=\"{description}\"/>"
            ),
        ))
    };
    vec![
        group("c-401", failing(401, "<html>Unauthorized</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-error-100", error("100", "Incorrect user credentials")),
        group("c-error-limit", error("500", "Request limit reached")),
        group("c-error-other", error("300", "Internal error")),
    ]
}

/// What the recording shows of Prowlarr's Headphones VIP (goldens `native/headphones.json` and
/// `native/headphones-clock.json`): the rules dredgr's follows unless a
/// difference is declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden(phase: Phase) -> (String, Value) {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let text = std::fs::read_to_string(path).expect("golden");
        let doc: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native headphones`"
        );
        (text, doc)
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

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// The key the goldens name is the one dredgr sends, and they hold it only by name.
    #[test]
    fn the_app_key_is_dredgrs_and_named() {
        assert_eq!(super::APP_KEY, dredgr_native::headphones::APP_KEY);
        for phase in [Phase::Cases, Phase::Clocked] {
            let (text, _) = golden(phase);
            assert!(!text.contains(super::APP_KEY) && text.contains("apikey={HEADPHONES_APP_KEY}"), "{phase:?}");
        }
    }

    /// Every search one GET of the app's categories, the key, the term, limit and offset, the
    /// credentials as Basic; TV, film, book, an artist, an unmapped category: nothing asked.
    #[test]
    fn headphones_asks_as_prowlarr() {
        let (_, doc) = golden(Phase::Cases);
        let base = "GET /api?t=search&extended=1";
        for (g, case, rest) in [
            ("modes-a", "rss", "&apikey={HEADPHONES_APP_KEY}&"),
            ("modes-a", "q-plus", "&apikey={HEADPHONES_APP_KEY}&q=AC%2520DC"),
            ("cats", "audio", "&cat=3000&apikey={HEADPHONES_APP_KEY}&q=Album"),
            ("cats", "mixed", "&cat=2000,3010&apikey={HEADPHONES_APP_KEY}&q=Album"),
            ("paging", "offset-zero", "&apikey={HEADPHONES_APP_KEY}&q=Album&offset=0"),
            ("paging", "limit-zero", "&apikey={HEADPHONES_APP_KEY}&q=Album"),
        ] {
            assert_eq!(uris(step(&doc, g, "search", Some(case))), [format!("{base}{rest}")], "{g} {case}");
        }
        for (g, case) in [
            ("modes-other", "tv-q"),
            ("modes-other", "movie-q"),
            ("modes-other", "book-q"),
            ("modes-music", "music-artist"),
            ("cats", "unmapped-audio"),
            ("cats", "custom"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let odd = step(&doc, "creds-odd", "search", Some("keyword"));
        let auth = odd["upstream"][0]["headers"]
            .as_array()
            .expect("headers")
            .iter()
            .find(|h| h[0] == "authorization")
            .map(|h| h[1].clone());
        assert_eq!(auth, Some(Value::from("Basic IGRyZWRnciB1c2VyIDpww6Rzczp34oKscmQg5pel")), "UTF-8, untrimmed");
        assert_eq!(uris(step(&doc, "e401", "search", Some("keyword"))).len(), 2, "a 401 asked twice");
    }

    /// Answers: Usenet releases; grabs sent to the enclosure (301), never fetched; an HTTP error
    /// naming XML read as a feed; error 100 a minute's back-off, the request limit an hour's.
    #[test]
    fn headphones_answers_as_observed() {
        let (_, doc) = golden(Phase::Cases);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!((stored["protocol"].as_str(), stored["supportsRedirect"].as_bool()), (Some("usenet"), Some(false)));
        for g in ["rows", "grab-html", "grab-401", "grab-500"] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!((grab["status"].as_u64(), uris(grab).len()), (Some(301), 0), "{g}");
        }
        assert_eq!(
            step(&doc, "e403-xml-feed", "search", Some("keyword"))["items"].as_array().map(Vec::len),
            Some(1),
            "a 403's feed read"
        );
        let (_, clock) = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-error-100", "search", Some("limited"))["indexer_status"]["backoff_s"], 60);
        assert_eq!(step(&clock, "c-error-limit", "search", Some("limited"))["indexer_status"]["backoff_s"], 3600);
    }
}
