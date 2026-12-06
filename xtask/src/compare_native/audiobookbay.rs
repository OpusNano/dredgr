//! AudioBook Bay: the model of its pages and the case table, recorded against Jackett only
//! (Prowlarr removed it). The site is WordPress: the newest posts at its root, a search at
//! `?s=<term>&tt=1`, the next page at `page/2/` with the same query (a 404 page past the last),
//! each post's page at `abss/<slug>/` with its info hash in a table. The pages are written in the
//! shape Jackett 0.25.103's `AudioBookBay.cs` reads (nothing was read from the site): a post's
//! `div.postTitle h2 a`, its `div.postInfo` (`Category:` the first line, no-break spaces between
//! genres), its `div.postContent` ending `Posted: <d MMM yyyy><br>Format: <f> / Bitrate:
//! <b><br>File Size: <n> <unit>s`; a post the site hides from robots as `div.post.re-ab`, its
//! HTML in base64; the pagination's link to page 2. Every term finds every post. Hashes are fake.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker { name: "audiobookbay", implementation: "AudioBookBay", groups, clocked, request_headers: &[], preset: None, api_host: false };

const HTML: &str = "text/html; charset=UTF-8";

/// The posts a page shows.
const PER_PAGE: usize = 9;

/// A post: its slug, title, genres, date, format, bitrate, size (number and unit), whether the
/// site hides it (base64).
#[derive(Clone)]
struct Post {
    slug: String,
    title: String,
    genres: &'static [&'static str],
    posted: &'static str,
    format: &'static str,
    bitrate: &'static str,
    size: &'static str,
    hidden: bool,
}

fn post(n: u32, title: &str) -> Post {
    let sizes = ["1.98 GBs", "512.4 MBs", "780 MBs", "2.04 GBs"];
    Post {
        slug: format!("{}-{n}", title.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-")),
        title: title.to_string(),
        genres: if n.is_multiple_of(2) { &["Fantasy", "Unabridged"] } else { &["Science Fiction", "Bestsellers"] },
        posted: ["4 Sep 2024", "14 Nov 2026", "29 Feb 2024", "1 Jan 2025"][n as usize % 4],
        format: if n.is_multiple_of(3) { "MP3" } else { "M4B" },
        bitrate: ["64 Kbps", "128 Kbps", "VBR"][n as usize % 3],
        size: sizes[n as usize % 4],
        hidden: false,
    }
}

/// The fake info hash of a post's page.
fn hash(slug: &str) -> String {
    let sum = dredgr_engine::sha1::sha1(slug.as_bytes());
    sum.iter().map(|b| format!("{b:02X}")).collect()
}

/// A post's HTML inside its `div.post` (what the site base64-encodes for a hidden one).
fn inner(p: &Post) -> String {
    let genres: String = p.genres.iter().map(|g| format!("{g}&nbsp; ")).collect();
    format!(
        "\n<div class=\"postTitle\"><h2><a href=\"/abss/{slug}/\" rel=\"bookmark\">{title}</a></h2></div>\n\
         <div class=\"postInfo\">Category: {genres}<br>Language: English<span style=\"margin-left:100px;\">Keywords: audiobook&nbsp; </span><br></div>\n\
         <div class=\"postMeta\"><span class=\"postLink\"><a href=\"/abss/{slug}/\">Audiobook Details</a></span><span class=\"postComments\"><a href=\"/abss/{slug}/#comments\">Comments</a></span></div>\n\
         <div class=\"postContent\">\n<div class=\"center\"><p class=\"center\"><a href=\"/abss/{slug}/\"><img src=\"/images/{slug}.jpg\" alt=\"{title}\" width=\"250\"></a></p></div>\n\
         <p style=\"center;\"></p>\n<p style=\"text-align:center;\">Posted: {posted}<br>Format: <span style=\"color:#a00;\">{format}</span> / Bitrate: <span style=\"color:#a00;\">{bitrate}</span><br>File Size: <span style=\"color:#00f;\">{num}</span> {unit}</p>\n</div>\n",
        slug = p.slug,
        title = p.title,
        posted = p.posted,
        format = p.format,
        bitrate = p.bitrate,
        num = p.size.split(' ').next().unwrap_or(""),
        unit = p.size.split(' ').nth(1).unwrap_or(""),
    )
}

fn post_html(p: &Post) -> String {
    if p.hidden {
        format!("<div class=\"post re-ab\">{}</div>\n", dredgr_engine::filter::base64_encode(inner(p).as_bytes()))
    } else {
        format!("<div class=\"post\">{}</div>\n", inner(p))
    }
}

/// A list page: `posts`, then the pagination when there is a next page.
fn list_page(posts: &[Post], next: bool) -> String {
    let body: String = posts.iter().map(post_html).collect();
    let nav = if next { "<div class=\"wp-pagenavi\"><span class=\"pages\">Page 1 of 2</span><span class=\"current\">1</span><a class=\"page larger\" href=\"/page/2/\">2</a><a class=\"nextpostslink\" rel=\"next\" href=\"/page/2/\">&raquo;</a></div>\n" } else { "" };
    format!("<!DOCTYPE html>\n<html><head><title>AudioBook Bay - Download Unabridged Audiobooks For Free</title></head>\n<body><div id=\"content\">\n{body}{nav}</div></body></html>\n")
}

/// A post's own page: its title, then the torrent's table with the info hash.
fn details_page(p: &Post) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><title>{title}</title></head><body><div id=\"content\"><div class=\"post\">\n<div class=\"postTitle\"><h1>{title}</h1></div>\n\
         <div class=\"postContent\"><table class=\"torrent_info\">\n<tr><td>Tracker:</td><td>udp://tracker.test:1337/announce</td></tr>\n<tr><td>Protocol:</td><td>udp</td></tr>\n\
         <tr><td>Info Hash:</td><td>{hash}</td></tr>\n<tr><td>Combined File Size:</td><td>1.98 GBs</td></tr>\n</table></div></div></div></body></html>\n",
        title = p.title,
        hash = hash(&p.slug),
    )
}

const NOT_FOUND: &str = "<!DOCTYPE html>\n<html><head><title>Page not found</title></head><body><div id=\"content\"><h2>Not Found</h2><p>Sorry, but you are looking for something that isn't here.</p></div></body></html>\n";

fn route(path: &str, status: u16, body: String) -> Value {
    json!({"method": "GET", "path": path, "status": status, "content_type": HTML, "body": body})
}

/// The mock site of `posts`: the first page (the root, any query), the second when there are
/// more, each post's page; `overrides` before them, every other path a 404 page.
fn site_of(posts: &[Post], overrides: Vec<Value>) -> Value {
    let mut routes = overrides;
    let (first, rest) = posts.split_at(posts.len().min(PER_PAGE));
    routes.push(route("", 200, list_page(first, !rest.is_empty())));
    if !rest.is_empty() {
        routes.push(route("page/2/", 200, list_page(rest, false)));
    }
    for p in posts {
        routes.push(route(&format!("abss/{}/", p.slug), 200, details_page(p)));
    }
    json!({"kind": "json", "total": 0, "routes": routes, "fallback": {"status": 404, "content_type": HTML, "body": NOT_FOUND}})
}

fn site(posts: &[Post]) -> Value {
    site_of(posts, Vec::new())
}

/// Twelve posts, two pages; the second and the eleventh hidden.
fn clean() -> Vec<Post> {
    let titles = [
        "The Way of Kings - Brandon Sanderson",
        "Project Hail Mary - Andy Weir",
        "Dune - Frank Herbert",
        "The Hobbit - J.R.R. Tolkien",
        "Leviathan Wakes - James S. A. Corey",
        "Mistborn: The Final Empire - Brandon Sanderson",
        "Red Rising - Pierce Brown",
        "The Martian - Andy Weir",
        "Café Society &amp; Other Stories - A. Writer",
        "Neuromancer - William Gibson",
        "Hyperion - Dan Simmons",
        "Foundation - Isaac Asimov",
    ];
    titles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut p = post(i as u32, t);
            p.hidden = i == 1 || i == 10;
            p
        })
        .collect()
}

/// Three posts: one page, no link to a second.
fn few() -> Vec<Post> {
    clean().into_iter().take(3).collect()
}

fn variant(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: Vec::new(), steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&clean()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: Vec::new(), steps: all }
}

fn groups() -> Vec<Group> {
    let latest = || search("rss", &[("t", "search")]);
    let keyword = || search("keyword", &[("t", "search"), ("q", "Brandon Sanderson")]);
    let one = |p: Post| site(&[p]);
    vec![
        // The search modes and terms, over two pages.
        variant(
            "modes",
            site(&clean()),
            vec![
                Step::Caps,
                Step::Test,
                latest(),
                keyword(),
                search("q-special", &[("t", "search"), ("q", "Re:Zero  kara & Co. +1 \"quoted\" O'Brien_x 100% Café")]),
                search("q-dots", &[("t", "search"), ("q", "The.Way.of.Kings")]),
                search("book-q", &[("t", "book"), ("q", "The Way of Kings")]),
                search("book-rss", &[("t", "book")]),
                search("limit", &[("t", "search"), ("q", "Dune"), ("limit", "4")]),
            ],
        ),
        // Categories: Audio/Audiobook, its parent, another.
        variant(
            "cats",
            site(&clean()),
            vec![
                search("audiobook", &[("t", "search"), ("q", "Dune"), ("cat", "3030")]),
                search("audio", &[("t", "search"), ("q", "Dune"), ("cat", "3000")]),
                search("movies", &[("t", "search"), ("q", "Dune"), ("cat", "2000")]),
            ],
        ),
        // One page only: no link to a second, which is a 404 page.
        variant("few", site(&few()), vec![keyword(), latest()]),
        // Rows and grabs: a post, a hidden one, one on the second page.
        variant("rows", site(&clean()), vec![latest(), Step::Grab { item: 0 }, Step::Grab { item: 1 }, Step::Grab { item: 11 }]),
        // A title past Latin-1 (dashes, quotes, another script).
        variant("title-characters", one(post(0, "The Wise Man\u{2019}s Fear \u{2014} Patrick Rothfuss (\u{65e5}\u{672c}\u{8a9e})")), vec![latest()]),
        // Format and bitrate unknown (`?`).
        variant(
            "unknown-format",
            one(Post { format: "?", bitrate: "?", ..post(0, "Unknown Format - Someone") }),
            vec![latest()],
        ),
        // A hidden post that is not base64, beside one that can be read.
        turned(
            "row-bad",
            {
                let mut posts = few();
                posts.truncate(1);
                let mut s = site(&posts);
                let good = post_html(&posts[0]);
                let bad = "<div class=\"post re-ab\">not base64!</div>\n";
                s["routes"][0]["body"] = json!(list_page(&[], false).replace("<div id=\"content\">\n", &format!("<div id=\"content\">\n{bad}{good}")));
                s
            },
            vec![keyword()],
        ),
        // A post's page gone, or without its info hash.
        turned(
            "grab-failures",
            site_of(
                &clean(),
                vec![
                    route(&format!("abss/{}/", clean()[0].slug), 404, NOT_FOUND.into()),
                    route(&format!("abss/{}/", clean()[2].slug), 200, "<!DOCTYPE html>\n<html><body><div class=\"post\"><div class=\"postTitle\"><h1>Dune - Frank Herbert</h1></div><p>No torrent.</p></div></body></html>\n".into()),
                ],
            ),
            vec![latest(), Step::Grab { item: 0 }, Step::Grab { item: 2 }],
        ),
        // The site's failures, after the add.
        turned("search-500", site_of(&clean(), vec![route("", 500, "<html><body>Internal Server Error</body></html>".into())]), vec![keyword()]),
        turned("search-none", site(&[]), vec![keyword()]),
        // An add while the site has nothing.
        variant("add-empty", site(&[]), Vec::new()),
    ]
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
