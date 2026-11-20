//! Torrent RSS Feed (TR-a, D-297): the model of a site's torrent RSS feed and the case table.
//! The protocol as Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentRss/*.cs`,
//! `Indexers/TorrentRssParser.cs`, `EzrssTorrentRssParser.cs` and `RssParser.cs` read it (read as
//! data, custom-code rule): one `GET` of the feed's full URL (the `baseUrl` setting, trailing
//! slashes trimmed) with the user's cookie if set, for an RSS search only (a search with a term
//! asks nothing); the feed's shape is guessed from one fetch of it (EZRSS's namespace, an
//! enclosure, a `size` or `Size` element, sizes in the description, seeders in the description)
//! and kept for 7 days per settings; every release is in category Other (8000).
//!
//! The groups are feeds of the shapes that guess tells apart, the feeds it refuses (no size,
//! sizes under 2 MiB, repeated guids, an item without a date or title, no items, HTML), the
//! fields' edges (dates, sizes, entities, relative links, magnets) and the settings (cookie,
//! allow zero size, default size); the clocked ones a feed failing after the add.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker { name: "torrentrss", implementation: "TorrentRssIndexer", groups, clocked, request_headers: &["cookie"], preset: Some("Torrent RSS Feed"), api_host: false };

/// A group's settings: the feed at `path` of the group's site, the cookie, Allow Zero Size and
/// Default Release Size (MB). All four are set on every add: the schema item's own values are
/// not relied on.
fn settings(path: &str, cookie: &str, zero: bool, default_mb: Option<f64>) -> Vec<(&'static str, Value)> {
    vec![("baseUrl", json!(format!("{{BASE}}{path}"))), ("cookie", json!(cookie)), ("allowZeroSize", json!(zero)), ("defaultReleaseSize", default_mb.map_or(Value::Null, |m| json!(m)))]
}

fn plain() -> Vec<(&'static str, Value)> {
    settings("feed.rss", "", false, None)
}

/// The publish date of item `i`: RFC 822, a minute apart, newest first.
fn date(i: usize) -> String {
    format!("Mon, 10 Nov 2025 {:02}:{:02}:00 +0000", 12 - i / 60, 59 - i % 60)
}

/// A large size in bytes for item `i` (over 2 MiB).
fn bytes(i: usize) -> u64 {
    1_468_006_400 + i as u64 * 1_048_577
}

/// An item of the given raw XML parts.
fn item(parts: &[String]) -> String {
    format!("<item>{}</item>", parts.concat())
}

fn el(name: &str, text: &str) -> String {
    format!("<{name}>{text}</{name}>")
}

fn title(i: usize) -> String {
    el("title", &format!("Some.Show.S01E{:02}.720p.HDTV.x264-GRP", i + 1))
}

fn guid(i: usize) -> String {
    format!(r#"<guid isPermaLink="true">{{BASE}}details.php?id={}</guid>"#, i + 1)
}

fn pub_date(i: usize) -> String {
    el("pubDate", &date(i))
}

fn file(i: usize) -> String {
    format!("{{BASE}}dl/{}.torrent", i + 1)
}

fn enclosure(url: &str, kind: &str, length: u64) -> String {
    format!(r#"<enclosure url="{url}" type="{kind}" length="{length}"/>"#)
}

/// Item `i` with a torrent enclosure of its size, its page as the link, comments: the common
/// shape.
fn enclosed(i: usize, extra: &[String]) -> String {
    let mut p = vec![title(i), guid(i), pub_date(i), el("link", &format!("{{BASE}}details.php?id={}", i + 1)), el("comments", &format!("{{BASE}}details.php?id={}#comments", i + 1)), enclosure(&file(i), "application/x-bittorrent", bytes(i))];
    p.extend_from_slice(extra);
    item(&p)
}

/// Item `i` without an enclosure, its file as the link.
fn linked(i: usize, extra: &[String]) -> String {
    let mut p = vec![title(i), guid(i), pub_date(i), el("link", &file(i))];
    p.extend_from_slice(extra);
    item(&p)
}

/// An RSS 2.0 document of `items`, `ns` added to the root's attributes.
fn feed_ns(items: &[String], ns: &str) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"{ns}><channel><title>Some Feed</title><link>{{BASE}}</link><description>Torrents</description>{}</channel></rss>"#, items.concat())
}

fn feed(items: &[String]) -> String {
    feed_ns(items, "")
}

/// A route at `path` answering every query.
fn route(path: &str, status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": path, "status": status, "content_type": content_type, "body": body})
}

/// The site: the feed's route and a file at `dl/<n>.torrent` for the first 130 items.
fn site_with(feed_route: Value) -> Value {
    let mut routes: Vec<Value> = (1..=130).map(|n| route(&format!("dl/{n}.torrent"), 200, "application/x-bittorrent", TORRENT)).collect();
    routes.push(feed_route);
    json!({"kind": "json", "total": 0, "routes": routes})
}

/// The site serving `body` as RSS at `feed.rss`.
fn site(body: &str) -> Value {
    site_with(route("feed.rss", 200, "application/rss+xml; charset=utf-8", body))
}

/// The common feed: `n` enclosed items.
fn common(n: usize) -> String {
    feed(&(0..n).map(|i| enclosed(i, &[])).collect::<Vec<_>>())
}

/// A group of `steps` after the site and the add.
fn group(name: &'static str, settings: Vec<(&'static str, Value)>, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }, Step::ForceIfRefused];
    all.extend(steps);
    Group { name, settings, steps: all }
}

fn rss() -> Step {
    search("rss", &[("t", "search")])
}

/// A feed of `body` whose add is refused or saved, then an RSS search either way (forced in if
/// refused, to see what a search does with it) and the first file.
fn shape(name: &'static str, settings: Vec<(&'static str, Value)>, body: String) -> Group {
    Group { name, settings, steps: vec![Step::Site { site: site(&body) }, Step::Add { force: false }, Step::ForceIfRefused, rss(), Step::Grab { item: 0 }] }
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // The search modes and paging on the common shape.
        group(
            "modes-a",
            plain(),
            site(&common(6)),
            vec![
                rss(),
                search("rss-again", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998")]),
                search("movie-rss", &[("t", "movie")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0320037")]),
                search("music-rss", &[("t", "music")]),
                search("book-rss", &[("t", "book")]),
            ],
        ),
        group(
            "modes-b",
            plain(),
            site(&common(6)),
            vec![
                Step::Caps,
                search("cat-other", &[("t", "search"), ("cat", "8000")]),
                search("cat-tv", &[("t", "search"), ("cat", "5000")]),
                search("cat-both", &[("t", "search"), ("cat", "5000,8000")]),
                search("cat-custom", &[("t", "search"), ("cat", "100001")]),
                search("tv-cat-tv", &[("t", "tvsearch"), ("cat", "5000,5040")]),
                rss(),
                Step::Grab { item: 0 },
                Step::Grab { item: 5 },
                Step::Test,
            ],
        ),
        // Paging over a long feed.
        group(
            "paging",
            plain(),
            site(&common(130)),
            vec![
                rss(),
                search("limit-10", &[("t", "search"), ("limit", "10")]),
                search("offset-100", &[("t", "search"), ("limit", "100"), ("offset", "100")]),
                search("offset-past", &[("t", "search"), ("offset", "200")]),
                search("maxage", &[("t", "search"), ("maxage", "1")]),
            ],
        ),
        // The file as the link, no enclosure, the size in the description.
        shape("link-desc", plain(), feed(&[linked(0, &[el("description", "Size: 1.37 GB")]), linked(1, &[el("description", "Size: 700 MB")]), linked(2, &[el("description", "Size: 2.5 GiB")]), linked(3, &[el("description", "Size: 1,234.5 MB")])])),
        // The size in a `size` element, then in a `Size` one, as text.
        shape("size-el", plain(), feed(&(0..4).map(|i| linked(i, &[el("size", &bytes(i).to_string())])).collect::<Vec<_>>())),
        shape("size-el-cap", plain(), feed(&[linked(0, &[el("Size", "1.4 GB")]), linked(1, &[el("Size", "700 MiB")]), linked(2, &[el("Size", "3,000 MB")]), linked(3, &[el("Size", &bytes(3).to_string())])])),
        // Both an enclosure under 2 MiB (the .torrent file's own length, as many sites write it)
        // and a size element.
        shape("small-enc-size", plain(), feed(&(0..4).map(|i| item(&[title(i), guid(i), pub_date(i), enclosure(&file(i), "application/x-bittorrent", 15_000 + i as u64), el("size", &bytes(i).to_string())])).collect::<Vec<_>>())),
        // An enclosure under 2 MiB and the size in the description.
        shape("small-enc-desc", plain(), feed(&(0..4).map(|i| item(&[title(i), guid(i), pub_date(i), enclosure(&file(i), "application/x-bittorrent", 15_000), el("description", &format!("Category: TV&lt;br/&gt;Size: {}.5 GB", i + 1))])).collect::<Vec<_>>())),
        // Sizes written every way the description reader might meet.
        shape(
            "size-formats",
            plain(),
            feed(
                &[
                    "Size: 1,234.5 MB", "1.5 GiB", "700 MB", "4.2GB", "Size 3.10 GB / 2 files", "2.5 TB", "Total size: 1024 KB and 3.4 GB", "512.123 MB", "1.5 gb", "Size: 1.2345 GB", "Size:1.1GB",
                    "1 468 006 400 bytes", "<![CDATA[<b>Size:</b> 2.2 GB<br/>Seeders: 5]]>",
                ]
                .iter()
                .enumerate()
                .map(|(i, d)| linked(i, &[el("description", d)]))
                .collect::<Vec<_>>(),
            ),
        ),
        // Sizes in the description for most items: more than half is enough.
        shape("desc-most", plain(), feed(&(0..5).map(|i| linked(i, &[el("description", if i < 3 { "Size: 1.5 GB" } else { "no size here" })])).collect::<Vec<_>>())),
        shape("desc-half", plain(), feed(&(0..4).map(|i| linked(i, &[el("description", if i < 2 { "Size: 1.5 GB" } else { "no size here" })])).collect::<Vec<_>>())),
        // Seeders and peers in the description, every pattern.
        shape(
            "seeders-desc",
            plain(),
            feed(
                &["Seeders: 12 Leechers: 3", "12 seeders, 4 leechers", "Peers: 20 Leechers: 5", "Seeds: 7 Peers: 9", "seeder: 1", "Seeders: 5 Peers: 30", "0 seeders 0 leechers", "nothing", "Leechers: 2", "SEEDERS:   44"]
                    .iter()
                    .enumerate()
                    .map(|(i, d)| enclosed(i, &[el("description", d)]))
                    .collect::<Vec<_>>(),
            ),
        ),
        // No seeders anywhere: the feed's releases get Prowlarr's default.
        shape("seeders-none", plain(), common(3)),
        // Magnets: as the link (size in the description), and as a magnet enclosure.
        shape(
            "magnet-link",
            plain(),
            feed(
                &(0..3)
                    .map(|i| {
                        let hash = format!("{:040x}", 0xabcdef_u64 * (i as u64 + 3));
                        item(&[title(i), guid(i), pub_date(i), el("link", &format!("magnet:?xt=urn:btih:{hash}&amp;dn=Some.Show.S01E{:02}&amp;tr=http%3A%2F%2Ftracker.test%2Fannounce", i + 1)), el("description", "Size: 1.5 GB")])
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
        shape(
            "magnet-enc",
            plain(),
            feed(
                &(0..3)
                    .map(|i| {
                        let hash = format!("{:040X}", 0x123456_u64 * (i as u64 + 3));
                        item(&[title(i), guid(i), pub_date(i), enclosure(&format!("magnet:?xt=urn:btih:{hash}&amp;dn=x&amp;tr=udp%3A%2F%2Ftracker.test%3A80"), "application/x-bittorrent;x-scheme-handler/magnet", bytes(i))])
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
        // An enclosure of another type, and a file enclosure beside one of another type.
        shape("wrong-type", plain(), feed(&(0..3).map(|i| item(&[title(i), guid(i), pub_date(i), enclosure(&file(i), "application/octet-stream", bytes(i))])).collect::<Vec<_>>())),
        shape("two-enc", plain(), feed(&(0..3).map(|i| item(&[title(i), guid(i), pub_date(i), enclosure(&format!("{{BASE}}img/{i}.jpg"), "image/jpeg", 30_000), enclosure(&file(i), "application/x-bittorrent", bytes(i))])).collect::<Vec<_>>())),
        // EZRSS: its namespace, its own elements.
        shape("ezrss", plain(), ezrss(0)),
        shape("ezrss-small", plain(), ezrss(1_000)),
        shape("ezrss-dtd", plain(), ezrss_dtd()),
        shape("ezrss-no-items", plain(), feed_ns(&[item(&[el("title", "No items exist - Try again later"), guid(0), pub_date(0), enclosure(&file(0), "application/x-bittorrent", bytes(0))])], r#" xmlns:torrent="http://xmlns.ezrss.it/0.1/""#)),
        // No size anywhere: refused unless zero sizes are allowed; a default size.
        shape("no-size", plain(), feed(&(0..3).map(|i| linked(i, &[])).collect::<Vec<_>>())),
        shape("no-size-zero", settings("feed.rss", "", true, None), feed(&(0..3).map(|i| linked(i, &[])).collect::<Vec<_>>())),
        shape("no-size-default", settings("feed.rss", "", true, Some(512.0)), feed(&(0..3).map(|i| linked(i, &[])).collect::<Vec<_>>())),
        shape("default-only", settings("feed.rss", "", false, Some(512.0)), feed(&(0..3).map(|i| linked(i, &[])).collect::<Vec<_>>())),
        shape("default-frac", settings("feed.rss", "", true, Some(0.5)), feed(&(0..3).map(|i| linked(i, &[])).collect::<Vec<_>>())),
        shape("default-with-sizes", settings("feed.rss", "", false, Some(512.0)), common(3)),
        // Sizes under 2 MiB everywhere.
        shape("small-desc", plain(), feed(&(0..3).map(|i| linked(i, &[el("description", "Size: 1.5 MB")])).collect::<Vec<_>>())),
        // Malformed feeds.
        shape("dup-guid", plain(), feed(&(0..3).map(|i| item(&[title(i), guid(0), pub_date(i), enclosure(&file(i), "application/x-bittorrent", bytes(i))])).collect::<Vec<_>>())),
        shape("no-guid", plain(), feed(&(0..3).map(|i| item(&[title(i), pub_date(i), enclosure(&file(i), "application/x-bittorrent", bytes(i))])).collect::<Vec<_>>())),
        shape("no-pubdate", plain(), feed(&[enclosed(0, &[]), item(&[title(1), guid(1), enclosure(&file(1), "application/x-bittorrent", bytes(1))]), enclosed(2, &[])])),
        shape("bad-date", plain(), feed(&[enclosed(0, &[]), item(&[title(1), guid(1), el("pubDate", "not a date"), enclosure(&file(1), "application/x-bittorrent", bytes(1))]), enclosed(2, &[])])),
        shape(
            "dates",
            plain(),
            feed(
                &["2025-11-10T12:00:00Z", "Mon, 10 Nov 2025 12:00:00 GMT", "10 Nov 2025 12:00:00 EST", "Mon, 10 Nov 2025 12:00:00 +0530", "2025-11-10 12:00:00", "Mon, 10 Nov 2025 12:00:00 -0800", "Monday, 10-Nov-25 12:00:00 UTC", "11/10/2025 12:00:00", "Sun, 10 Nov 2025 12:00:00 +0000", "1762776000"]
                    .iter()
                    .enumerate()
                    .map(|(i, d)| item(&[title(i), guid(i), el("pubDate", d), enclosure(&file(i), "application/x-bittorrent", bytes(i))]))
                    .collect::<Vec<_>>(),
            ),
        ),
        shape("empty-title", plain(), feed(&[enclosed(0, &[]), item(&[el("title", " "), guid(1), pub_date(1), enclosure(&file(1), "application/x-bittorrent", bytes(1))])])),
        shape("no-title", plain(), feed(&[enclosed(0, &[]), item(&[guid(1), pub_date(1), enclosure(&file(1), "application/x-bittorrent", bytes(1))])])),
        shape("no-link", plain(), feed(&[linked(0, &[el("size", &bytes(0).to_string())]), item(&[title(1), guid(1), pub_date(1), el("size", &bytes(1).to_string())])])),
        shape("ftp-link", plain(), feed(&[linked(0, &[el("size", &bytes(0).to_string())]), item(&[title(1), guid(1), pub_date(1), el("link", "ftp://files.test/1.torrent"), el("size", &bytes(1).to_string())])])),
        shape("empty", plain(), feed(&[])),
        shape("no-channel", plain(), r#"<?xml version="1.0"?><rss version="2.0"></rss>"#.to_string()),
        shape("atom", plain(), r#"<?xml version="1.0" encoding="utf-8"?><feed xmlns="http://www.w3.org/2005/Atom"><title>x</title><entry><title>Some.Show.S01E01</title><link href="{BASE}dl/1.torrent"/><updated>2025-11-10T12:00:00Z</updated></entry></feed>"#.to_string()),
        // Text and links.
        shape(
            "entities",
            plain(),
            feed(&[
                item(&[el("title", "Caf&#233; &amp; &lt;Sp&eacute;cial&gt; &quot;Quoted&quot;&nbsp;S01E01"), guid(0), pub_date(0), enclosure(&file(0), "application/x-bittorrent", bytes(0))]),
                item(&[el("title", "<![CDATA[CData & <Raw> S01E02]]>"), guid(1), pub_date(1), enclosure(&file(1), "application/x-bittorrent", bytes(1))]),
                item(&[el("title", "Ctrl\u{1}Char\u{b}S01E03 &amp;amp; Dash – ü"), guid(2), pub_date(2), enclosure(&file(2), "application/x-bittorrent", bytes(2))]),
                item(&[el("title", "  Spaced   Title  S01E04  "), guid(3), pub_date(3), enclosure(&file(3), "application/x-bittorrent", bytes(3))]),
                item(&[el("title", "Undefined &bogus; Entity S01E05"), guid(4), pub_date(4), enclosure(&file(4), "application/x-bittorrent", bytes(4))]),
            ]),
        ),
        shape(
            "relative",
            plain(),
            feed(&[
                item(&[title(0), guid(0), pub_date(0), enclosure("/dl/1.torrent", "application/x-bittorrent", bytes(0)), el("comments", "/details.php?id=1")]),
                item(&[title(1), guid(1), pub_date(1), enclosure("dl/2.torrent", "application/x-bittorrent", bytes(1)), el("comments", "details.php?id=2")]),
                item(&[title(2), guid(2), pub_date(2), enclosure("//other.test/dl/3.torrent", "application/x-bittorrent", bytes(2))]),
                item(&[title(3), guid(3), pub_date(3), enclosure("{BASE}dl/4.torrent?x=a b", "application/x-bittorrent", bytes(3))]),
            ]),
        ),
        shape("bom", plain(), format!("\u{feff}{}", common(2))),
        // Answers that are not a feed.
        Group { name: "html", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 200, "text/html; charset=utf-8", "<html><body>Login</body></html>")) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        Group { name: "rss-as-html", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 200, "text/html", &common(3))) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        Group { name: "rss-as-text", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 200, "text/plain", &common(3))) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        Group { name: "garbage", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 200, "application/rss+xml", "this is not xml")) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        Group { name: "http-404", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 404, "text/html", "<html>Not Found</html>")) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        Group { name: "http-500", settings: plain(), steps: vec![Step::Site { site: site_with(route("feed.rss", 500, "text/html", "<html>Error</html>")) }, Step::Add { force: false }, Step::ForceIfRefused, rss()] },
        // The settings: a cookie and a feed URL with a query, a trailing slash.
        group("cookie", settings("rss.php?passkey=dredgrpass&cat=1,2", "uid=1; pass=dredgrcookie", false, None), site_with(route("rss.php", 200, "application/rss+xml", &common(3))), vec![rss(), Step::Grab { item: 0 }, Step::Test]),
        group("cookie-bad", settings("feed.rss", "garbage", false, None), site(&common(2)), vec![rss()]),
        group("slash", settings("feed/", "", false, None), site_with(route("feed", 200, "application/rss+xml", &common(2))), vec![rss()]),
        group("spaces", settings(" feed.rss  ", "", false, None), site(&common(2)), vec![rss()]),
        // The shape is guessed once: a feed that changes it after the add.
        Group {
            name: "shape-change",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&common(3)) },
                Step::Add { force: false },
                rss(),
                Step::Site { site: site(&feed(&(0..3).map(|i| linked(i, &[el("description", "Size: 1.5 GB")])).collect::<Vec<_>>())) },
                search("changed", &[("t", "search")]),
                Step::Test,
                search("after-test", &[("t", "search")]),
            ],
        },
        // A feed empty at the add (forced), then with items, added again.
        Group { name: "empty-then", settings: plain(), steps: vec![Step::Site { site: site(&feed(&[])) }, Step::Add { force: true }, Step::Site { site: site(&common(2)) }, Step::Retry, rss(), search("rss-again", &[("t", "search")])] },
    ];
    g.sort_by_key(|g| g.name);
    g
}

/// An EZRSS feed: its namespace, `torrent:` elements, each item's content length `length`
/// (0: a large one per item), seeds and peers.
fn ezrss(length: u64) -> String {
    let items: Vec<String> = (0..3)
        .map(|i| {
            let hash = format!("{:040X}", 0xfeed_u64 * (i as u64 + 1));
            let len = if length == 0 { bytes(i) } else { length };
            item(&[
                title(i),
                el("link", &format!("{{BASE}}details.php?id={}", i + 1)),
                el("guid", &format!("{{BASE}}details.php?id={}", i + 1)),
                pub_date(i),
                enclosure(&file(i), "application/x-bittorrent", 0),
                format!("<torrent:contentLength>{len}</torrent:contentLength><torrent:infoHash>{hash}</torrent:infoHash><torrent:magnetURI><![CDATA[magnet:?xt=urn:btih:{hash}&dn=x]]></torrent:magnetURI><torrent:seeds>{}</torrent:seeds><torrent:peers>{}</torrent:peers><torrent:verified>0</torrent:verified><torrent:fileName>x.torrent</torrent:fileName>", 10 + i, 30 + i),
            ])
        })
        .collect();
    feed_ns(&items, r#" xmlns:torrent="http://xmlns.ezrss.it/0.1/""#)
}

/// An EZRSS feed known by its DTD alone, without the namespace on the root.
fn ezrss_dtd() -> String {
    let body = ezrss(0).replacen(r#" xmlns:torrent="http://xmlns.ezrss.it/0.1/""#, "", 1).replace("<torrent:", "<").replace("</torrent:", "</");
    body.replacen("<rss", r#"<!DOCTYPE torrent PUBLIC "-//bitTorrent//DTD torrent 0.1//EN" "http://xmlns.ezrss.it/0.1/dtd/"><rss"#, 1)
}

/// The clocked groups: a feed that fails after the add, held, then back.
fn clocked() -> Vec<Group> {
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = route("feed.rss", status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: plain(),
        steps: vec![
            Step::Site { site: site(&common(3)) },
            Step::Add { force: false },
            search("first", &[("t", "search")]),
            Step::Site { site: failing },
            search("failing", &[("t", "search")]),
            search("held", &[("t", "search")]),
            search("held-keyword", &[("t", "search"), ("q", "Some Show")]),
            Step::Site { site: site(&common(3)) },
            Step::Past,
            search("after", &[("t", "search")]),
        ],
    };
    vec![
        group("c-500", failing(500, "text/html", "<html>Server Error</html>", None)),
        group("c-429-after", failing(429, "text/plain", "Too many requests", Some("120"))),
        group("c-html", failing(200, "text/html", "<html><body>Login</body></html>", None)),
        group("c-garbage", failing(200, "application/rss+xml", "not xml", None)),
    ]
}

/// What the recording shows of Prowlarr's Torrent RSS Feed (goldens `native/torrentrss.json` and
/// `native/torrentrss-clock.json`; `docs/research/torrent-rss.md`): the rules dredgr's follows
/// (TR-b) unless a difference is declared there.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden(phase: Phase) -> Value {
        let path = rig::root().join(format!("verify/golden/prowlarr-{}/native/{}.json", rig::pin("PROWLARR_VERSION"), phase.stem(&super::TRACKER)));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(&super::TRACKER, phase).as_str(), "the model changed: `cargo xt compare native torrentrss`");
        doc
    }

    fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
        doc["groups"].as_array().expect("groups").iter().find(|x| x["name"] == g).unwrap_or_else(|| panic!("no group {g}"))
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"].as_array().expect("steps").iter().find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c)).unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn uris(s: &Value) -> Vec<&str> {
        s["upstream"].as_array().expect("upstream").iter().map(|u| u["uri"].as_str().expect("uri")).collect()
    }

    fn items<'a>(doc: &'a Value, g: &str, case: &str) -> &'a [Value] {
        step(doc, g, "search", Some(case))["items"].as_array().unwrap_or_else(|| panic!("{g} {case}: no feed"))
    }

    /// One attribute of every item.
    fn col<'a>(items: &'a [Value], key: &str) -> Vec<&'a str> {
        items.iter().map(|i| i[key].as_str().unwrap_or("-")).collect()
    }

    /// The add fetches the feed twice (the shape's guess, then the test's search), a later RSS
    /// search once (the guess kept), with RSS's `Accept` and the cookie as written; a search with
    /// a term or an id, a category other than Other, or an offset asks nothing and answers
    /// empty; `limit` is not applied; the address is trimmed of trailing slashes, refused with a
    /// leading space; caps are Other only, `q` in every mode.
    #[test]
    fn torrentrss_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let add = step(&doc, "modes-a", "add", None);
        assert_eq!((add["status"].as_u64(), uris(add)), (Some(201), vec!["/feed.rss", "/feed.rss"]));
        assert_eq!(add["upstream"][0]["headers"], serde_json::json!([["accept", "application/rss+xml, text/rss+xml, application/xml, text/xml"]]));
        for (g, case, asked, n) in [
            ("modes-a", "rss", 1, 6),
            ("modes-a", "rss-again", 1, 6),
            ("modes-a", "keyword", 0, 0),
            ("modes-a", "tv-rss", 1, 6),
            ("modes-a", "tv-q", 0, 0),
            ("modes-a", "tv-tvdb", 0, 0),
            ("modes-a", "movie-imdb", 0, 0),
            ("modes-a", "book-rss", 1, 6),
            ("modes-b", "cat-other", 1, 6),
            ("modes-b", "cat-tv", 0, 0),
            ("modes-b", "cat-both", 1, 6),
            ("modes-b", "cat-custom", 0, 0),
            ("paging", "limit-10", 1, 130),
            ("paging", "offset-100", 0, 0),
            ("paging", "maxage", 1, 0),
        ] {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!((s["status"].as_u64(), uris(s).len(), s["items"].as_array().map_or(0, Vec::len)), (Some(200), asked, n), "{g} {case}");
        }
        let cookie = step(&doc, "cookie", "search", Some("rss"));
        assert_eq!(uris(cookie), ["/rss.php?passkey=dredgrpass&cat=1,2"]);
        assert_eq!(cookie["upstream"][0]["headers"][0], serde_json::json!(["cookie", "uid=1; pass=dredgrcookie"]));
        assert_eq!(uris(step(&doc, "slash", "search", Some("rss"))), ["/feed"]);
        let spaces = step(&doc, "spaces", "add", None);
        assert_eq!((spaces["status"].as_u64(), uris(spaces).len(), spaces["errors"][0]["propertyName"].as_str()), (Some(400), 0, Some("BaseUrl")));
        let caps = step(&doc, "modes-b", "caps", None)["body"].as_str().expect("caps");
        assert!(caps.contains(r#"<category id="8000" name="Other" />"#) && !caps.contains("<subcat"), "{caps}");
    }

    /// The adds refused (also with `forceSave`: Prowlarr guesses the shape when it saves) and
    /// Prowlarr's message for each.
    #[test]
    fn torrentrss_refuses_prowlarrs_feeds() {
        let doc = golden(Phase::Cases);
        let not_supported = "Indexer feed is not supported: ";
        for (g, why) in [
            ("no-size", "Feed doesn't contain the release content size."),
            ("default-only", "Feed doesn't contain the release content size."),
            ("desc-half", "Feed doesn't contain the release content size."),
            ("small-desc", "Feed doesn't contain the release content size."),
            ("ezrss-small", "Feed doesn't contain the release content size."),
            ("dup-guid", "Feed contains releases with same guid, rejecting malformed rss feed."),
            ("empty-title", "Feed contains releases without title."),
            ("wrong-type", "Failed to find a valid download url in the feed."),
            ("no-link", "Failed to find a valid download url in the feed."),
            ("ftp-link", "Failed to find a valid download url in the feed."),
            ("empty", "Empty feed, cannot check if feed is parsable."),
            ("no-channel", "Empty feed, cannot check if feed is parsable."),
            ("atom", "Empty feed, cannot check if feed is parsable."),
            ("html", "Empty feed, cannot check if feed is parsable."),
            ("ezrss-no-items", "Unable to parse indexer: No results were found"),
            ("no-pubdate", "Unable to parse indexer: Each item in the RSS feed must have a pubDate element with a valid publish date."),
            ("rss-as-html", "Unable to parse indexer: Indexer responded with html content. Site is likely blocked or unavailable."),
        ] {
            for kind in ["add", "force"] {
                let s = step(&doc, g, kind, None);
                assert_eq!((s["status"].as_u64(), s["errors"][0]["errorMessage"].as_str()), (Some(400), Some(format!("{not_supported}{why}").as_str())), "{g} {kind}");
            }
        }
        for g in ["http-404", "http-500"] {
            let msg = step(&doc, g, "add", None)["errors"][0]["errorMessage"].as_str().expect("message").to_string();
            assert!(msg.starts_with(&format!("{not_supported}Could not parse feed from http://")), "{g}: {msg}");
        }
        // Not XML, a byte order mark, a cookie without `=`: .NET's own errors.
        for (g, end) in [("garbage", "Data at the root level is invalid. Line 1, position 1."), ("bom", "Data at the root level is invalid. Line 1, position 1."), ("cookie-bad", "Index was outside the bounds of the array.")] {
            let msg = step(&doc, g, "force", None)["errors"][0]["errorMessage"].as_str().expect("message").to_string();
            assert!(msg.starts_with("Unable to connect to indexer") && msg.ends_with(end), "{g}: {msg}");
        }
        assert_eq!(step(&doc, "empty-then", "retry", None)["status"], 201);
    }

    /// The fields: sizes from the enclosure, a `size`/`Size` element or the description (K, M,
    /// G as powers of 1024, at most three decimals, the first size in the text), the default
    /// size in MB; seeders and peers from the description by Prowlarr's patterns, else 1; EZRSS'
    /// own elements; the info hash from a magnet; an item whose date cannot be read left out;
    /// a title missing `Unknown`; entities decoded, control characters dropped; every release
    /// in Other.
    #[test]
    fn torrentrss_reads_prowlarrs_fields() {
        let doc = golden(Phase::Cases);
        assert_eq!(col(items(&doc, "link-desc", "rss"), "size"), ["1471026299", "734003200", "2684354560", "1294467072"]);
        assert_eq!(col(items(&doc, "size-el-cap", "rss"), "size"), ["1503238554", "734003200", "3145728000", "1471152131"]);
        assert_eq!(col(items(&doc, "small-enc-desc", "rss"), "size"), ["1610612736", "2684354560", "3758096384", "4831838208"]);
        assert_eq!(col(items(&doc, "small-enc-size", "rss"), "size")[0], "1468006400");
        assert_eq!(
            col(items(&doc, "size-formats", "rss"), "size"),
            ["1294467072", "1610612736", "734003200", "4509715661", "3328599654", "0", "1048576", "536999887", "1610612736", "0", "1181116006", "0", "2362232013"]
        );
        assert_eq!(col(items(&doc, "desc-most", "rss"), "size"), ["1610612736", "1610612736", "1610612736", "0", "0"]);
        assert_eq!(col(items(&doc, "no-size-zero", "rss"), "size"), ["0", "0", "0"]);
        assert_eq!(col(items(&doc, "no-size-default", "rss"), "size"), ["536870912"; 3]);
        assert_eq!(col(items(&doc, "default-frac", "rss"), "size"), ["524288"; 3]);
        assert_eq!(col(items(&doc, "default-with-sizes", "rss"), "size")[0], "1468006400");
        let seeders = items(&doc, "seeders-desc", "rss");
        assert_eq!(col(seeders, "attr:seeders"), ["12", "12", "0", "1", "1", "5", "0", "1", "1", "44"]);
        assert_eq!(col(seeders, "attr:peers"), ["24", "16", "20", "7", "1", "5", "0", "1", "1", "1"]);
        assert_eq!(col(items(&doc, "seeders-none", "rss"), "attr:seeders"), ["1"; 3]);
        let ez = items(&doc, "ezrss", "rss");
        assert_eq!((col(ez, "attr:seeders"), col(ez, "attr:peers"), col(ez, "size")[0]), (vec!["10", "11", "12"], vec!["30", "31", "32"], "1468006400"));
        assert_eq!(col(ez, "attr:infohash")[0], "000000000000000000000000000000000000FEED");
        assert_eq!(col(items(&doc, "ezrss-dtd", "rss"), "attr:seeders"), ["10", "11", "12"]);
        assert_eq!(col(items(&doc, "magnet-link", "rss"), "attr:infohash")[0], "00000000000000000000000000000000020369CD");
        assert_eq!(step(&doc, "magnet-link", "grab", None)["status"], 301);
        assert_eq!(col(items(&doc, "bad-date", "rss"), "title").len(), 2);
        let dates = items(&doc, "dates", "rss");
        assert_eq!(col(dates, "pubDate"), ["Mon, 10 Nov 2025 12:00:00 +0000", "Mon, 10 Nov 2025 12:00:00 +0000", "Mon, 10 Nov 2025 12:00:00 +0000", "Mon, 10 Nov 2025 06:30:00 +0000", "Mon, 10 Nov 2025 12:00:00 +0000", "Mon, 10 Nov 2025 20:00:00 +0000", "Mon, 10 Nov 2025 12:00:00 +0000", "Mon, 10 Nov 2025 12:00:00 +0000"]);
        assert_eq!(col(items(&doc, "no-title", "rss"), "title"), ["Some.Show.S01E01.720p.HDTV.x264-GRP", "Unknown"]);
        assert_eq!(col(items(&doc, "entities", "rss"), "title"), ["Café & <Spécial> \"Quoted\"\u{a0}S01E01", "CData & <Raw> S01E02", "CtrlCharS01E03 &amp; Dash – ü", "  Spaced   Title  S01E04  ", "Undefined & Entity S01E05"]);
        assert!(items(&doc, "modes-a", "rss").iter().all(|i| i["category"] == "8000"));
        // The shape guessed at the add is kept: a feed that changes it reads with the old one.
        assert_eq!(col(items(&doc, "shape-change", "changed"), "size"), ["0"; 3]);
        assert_eq!(uris(step(&doc, "shape-change", "test", None)), ["/feed.rss"]);
    }

    /// A failing feed after the add: a 500 asked three times, every failure Prowlarr's 429 to
    /// the app, 60 s of back-off (300 s for a 429 with `Retry-After: 120`), nothing asked while
    /// held, the feed asked again once it ran out.
    #[test]
    fn torrentrss_backs_off_as_prowlarr() {
        let doc = golden(Phase::Clocked);
        for (g, asked, backoff) in [("c-500", 3, 60), ("c-429-after", 1, 300), ("c-html", 1, 60), ("c-garbage", 1, 60)] {
            let failing = step(&doc, g, "search", Some("failing"));
            assert_eq!((failing["status"].as_u64(), uris(failing).len(), failing["indexer_status"]["backoff_s"].as_i64()), (Some(429), asked, Some(backoff)), "{g}");
            for case in ["held", "held-keyword"] {
                let s = step(&doc, g, "search", Some(case));
                assert_eq!((s["status"].as_u64(), uris(s).len()), (Some(429), 0), "{g} {case}");
            }
            let after = step(&doc, g, "search", Some("after"));
            assert_eq!((after["status"].as_u64(), uris(after).len()), (Some(200), 1), "{g}");
        }
    }
}
