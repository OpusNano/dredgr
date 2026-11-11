//! The documents the *arr apps read: the Torznab result feed, the caps document and the error
//! document.
//!
//! Everything here follows what Prowlarr 2.7.0 sends, as captured by `cargo xtask compare` in
//! `verify/golden/prowlarr-<version>/feed/`: element and attribute order, which attributes are
//! written and when, number and date formats, escaping, two-space indentation. Where dredgr
//! deliberately differs (the server title, the download link) the difference is named at the
//! place it is made and listed in `verify/EXPLAINED.toml`.
//!
//! The writers append to a `String` in one pass; nothing is built as a tree.

use std::fmt::Write as _;

use dredgr_engine::categories::{self, CategoryMap};
use dredgr_engine::date::{self, Timestamp, Zone};
use dredgr_engine::definition::{Definition, Modes, Privacy};
use dredgr_engine::json::dotnet_double;
use dredgr_engine::release::Release;

/// What the server calls itself in feeds and caps (Prowlarr writes `Prowlarr`; the apps do not
/// read it).
pub const SERVER_TITLE: &str = "dredgr";

/// The media type of every document here (Prowlarr's, for feeds, caps and errors alike).
pub const CONTENT_TYPE: &str = "application/rss+xml";

const DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

/// The indexer a feed comes from, as written in each item's `prowlarrindexer` element.
pub struct FeedIndexer<'a> {
    pub id: u32,
    pub name: &'a str,
    pub privacy: Option<Privacy>,
}

/// Text as XML element content: `&`, `<` and `>` escaped (quotes are not, as in Prowlarr's
/// feeds). Characters XML 1.0 cannot hold at all are dropped, so the document stays well formed.
/// **Probe**: what Prowlarr does with such characters (its XML writer refuses them).
pub fn push_text(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

/// Text as an attribute value in double quotes: also `"` escaped, and line breaks and tabs as
/// character references so they survive attribute-value normalisation.
pub fn push_attr(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\t' => out.push_str("&#x9;"),
            c if xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

/// `ddd, dd MMM yyyy HH:mm:ss zzz` in the server's zone, e.g. `Fri, 06 Nov 2026 22:20:00 +0100`
/// (Prowlarr's `pubDate`). Prowlarr writes `+0000` for a date that came from `now`; the instant
/// is the same, and the apps read the offset.
pub fn pub_date(t: Timestamp, zone: &dyn Zone) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let offset = zone.offset_at(t.0);
    let local = t.0 + i64::from(offset);
    let days = local.div_euclid(86_400);
    let (y, m, d) = date::civil_from_days(days);
    let s = local.rem_euclid(86_400);
    let sign = if offset < 0 { '-' } else { '+' };
    let o = offset.unsigned_abs();
    format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} {sign}{:02}{:02}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[m as usize - 1],
        s / 3600,
        s % 3600 / 60,
        s % 60,
        o / 3600,
        o % 3600 / 60
    )
}

/// `MM/dd/yyyy HH:mm:ss` in the server's zone, the form of the time in Prowlarr's "disabled
/// till" message.
pub fn short_local(t: Timestamp, zone: &dyn Zone) -> String {
    let local = t.0 + i64::from(zone.offset_at(t.0));
    let (y, m, d) = date::civil_from_days(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    format!("{m:02}/{d:02}/{y:04} {:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

fn privacy_text(p: Option<Privacy>) -> &'static str {
    match p {
        Some(Privacy::Private) => "private",
        Some(Privacy::SemiPrivate) => "semi-private",
        Some(Privacy::Public) | None => "public",
    }
}

/// The Torznab feed for a search's releases, in the order given. `link` returns the download
/// link handed to the apps for a release (minted by the server, `crate::links`).
pub fn write_feed(out: &mut String, indexer: &FeedIndexer<'_>, releases: &[Release], link: &mut dyn FnMut(&Release) -> String, zone: &dyn Zone) {
    out.reserve(256 + releases.len() * 2200);
    out.push_str(DECLARATION);
    out.push_str("<rss version=\"1.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n");
    out.push_str("  <channel>\n    <atom:link rel=\"self\" type=\"application/rss+xml\" />\n    <title>");
    out.push_str(SERVER_TITLE);
    out.push_str("</title>\n");
    for r in releases {
        write_item(out, indexer, r, &link(r), zone);
    }
    out.push_str("  </channel>\n</rss>");
}

fn element(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, "      <{name}>");
    push_text(out, value);
    let _ = writeln!(out, "</{name}>");
}

fn attr(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, "      <torznab:attr name=\"{name}\" value=\"");
    push_attr(out, value);
    out.push_str("\" />\n");
}

fn write_item(out: &mut String, indexer: &FeedIndexer<'_>, r: &Release, link: &str, zone: &dyn Zone) {
    out.push_str("    <item>\n");
    element(out, "title", &r.title);
    match &r.description {
        Some(d) => element(out, "description", d),
        None => out.push_str("      <description />\n"),
    }
    // The guid is the site's own download link, else the magnet (observed for both); a release
    // with neither has its details page. **Probe**: the last case (no corpus row reaches it yet).
    if let Some(guid) = r.download.as_deref().or(r.magnet.as_deref()).or(r.details.as_deref()) {
        element(out, "guid", guid);
    }
    let _ = write!(out, "      <prowlarrindexer id=\"{}\" type=\"{}\">", indexer.id, privacy_text(indexer.privacy));
    push_text(out, indexer.name);
    out.push_str("</prowlarrindexer>\n");
    if let Some(d) = &r.details {
        element(out, "comments", d);
    }
    element(out, "pubDate", &pub_date(r.published, zone));
    if let Some(size) = r.size {
        element(out, "size", &size.to_string());
    }
    element(out, "link", link);
    for c in &r.categories {
        element(out, "category", &c.to_string());
    }
    out.push_str("      <enclosure url=\"");
    push_attr(out, link);
    let _ = writeln!(out, "\" length=\"{}\" type=\"application/x-bittorrent\" />", r.size.unwrap_or(0));
    for c in &r.categories {
        attr(out, "category", &c.to_string());
    }
    // Tags from the volume factors (observed: 0 freeleech, 0.5 halfleech, 2 doubleupload).
    // **Probe**: other values (0.25, 0.75, upload factors above 2).
    match r.download_volume_factor {
        Some(0.0) => attr(out, "tag", "freeleech"),
        Some(0.5) => attr(out, "tag", "halfleech"),
        _ => {}
    }
    if r.upload_volume_factor == Some(2.0) {
        attr(out, "tag", "doubleupload");
    }
    // Always written, empty when the release has none (observed).
    attr(out, "genre", r.genre.as_deref().unwrap_or(""));
    let num = |v: Option<u64>| v.map(|n| n.to_string());
    for (name, value) in [
        ("rageid", num(r.tvrage)),
        ("tvdbid", num(r.tvdb)),
        ("imdb", r.imdb.map(|n| format!("{n:07}"))),
        ("tmdbid", num(r.tmdb)),
        ("traktid", num(r.trakt)),
        ("tvmazeid", num(r.tvmaze)),
        ("doubanid", num(r.douban)),
        ("seeders", num(r.seeders)),
        ("files", num(r.files)),
        ("grabs", num(r.grabs)),
        ("peers", num(r.peers())),
        ("year", r.year.map(|y| y.to_string())),
        ("author", r.author.clone()),
        ("booktitle", r.book_title.clone()),
        ("artist", r.artist.clone()),
        ("album", r.album.clone()),
        ("label", r.label.clone()),
        ("track", r.track.clone()),
        ("infohash", r.infohash.clone()),
        ("minimumratio", r.minimum_ratio.map(dotnet_double)),
        ("minimumseedtime", num(r.minimum_seed_time)),
        ("downloadvolumefactor", r.download_volume_factor.map(dotnet_double)),
        ("uploadvolumefactor", r.upload_volume_factor.map(dotnet_double)),
        // Prowlarr writes the poster as `coverurl`; `publisher` and `magneturl` are not written
        // at all (observed with every field set).
        ("coverurl", r.poster.clone()),
    ] {
        if let Some(v) = value {
            attr(out, name, &v);
        }
    }
    out.push_str("    </item>\n");
}

/// The search parameters of each mode in the order Prowlarr writes them, whatever order the
/// definition uses (observed with every parameter the corpus uses). Parameters outside these
/// lists follow in the definition's order (**Probe**; the corpus has none).
const TV_ORDER: &[&str] = &["q", "season", "ep", "imdbid", "tvdbid", "rid", "tvmazeid", "traktid", "tmdbid", "doubanid", "genre", "year"];
const MOVIE_ORDER: &[&str] = &["q", "imdbid", "tmdbid", "traktid", "genre", "doubanid", "year"];
const MUSIC_ORDER: &[&str] = &["q", "album", "artist", "label", "track", "year", "genre"];
const BOOK_ORDER: &[&str] = &["q", "title", "author", "publisher", "genre", "year"];

fn mode_params(params: &[String], order: &[&str]) -> String {
    let mut out: Vec<&str> = order.iter().copied().filter(|p| params.iter().any(|x| x == p)).collect();
    for p in params {
        if !order.contains(&p.as_str()) && !out.contains(&p.as_str()) {
            out.push(p);
        }
    }
    out.join(",")
}

fn search_element(out: &mut String, element: &str, params: Option<&Vec<String>>, order: &[&str]) {
    match params {
        Some(p) => {
            let _ = writeln!(out, "    <{element} available=\"yes\" supportedParams=\"{}\" />", mode_params(p, order));
        }
        None => {
            let _ = writeln!(out, "    <{element} available=\"no\" supportedParams=\"q\" />");
        }
    }
}

/// Sort key for custom category names. Prowlarr's order is a culture-aware one: case is only a
/// tie-break, lower case first (observed: `D-a`, `D-A`, `D-ab`, `D-other`, `D-Other`). Compared
/// here by lower-cased text, then by that tie-break. **Probe**: punctuation and non-ASCII names.
fn culture_key(name: &str) -> (String, Vec<bool>) {
    (name.to_lowercase(), name.chars().map(char::is_uppercase).collect())
}

/// The caps document of a definition.
pub fn write_caps(out: &mut String, def: &Definition, map: &CategoryMap) {
    out.push_str(DECLARATION);
    out.push_str("<caps>\n");
    let _ = writeln!(out, "  <server title=\"{SERVER_TITLE}\" />");
    out.push_str("  <limits default=\"100\" max=\"100\" />\n  <searching>\n");
    let Modes { search, tv_search, movie_search, music_search, book_search } = &def.caps.modes;
    search_element(out, "search", search.as_ref(), &["q"]);
    search_element(out, "tv-search", tv_search.as_ref(), TV_ORDER);
    search_element(out, "movie-search", movie_search.as_ref(), MOVIE_ORDER);
    search_element(out, "music-search", music_search.as_ref(), MUSIC_ORDER);
    // `audio-search` repeats `music-search` (observed).
    search_element(out, "audio-search", music_search.as_ref(), MUSIC_ORDER);
    search_element(out, "book-search", book_search.as_ref(), BOOK_ORDER);
    out.push_str("  </searching>\n  <categories>\n");

    // Standard categories by id, each parent with the children the definition maps; a parent
    // appears when only a child is mapped (observed: 3040 brings 3000).
    let mut standard: Vec<u32> = map.mappings.iter().map(|m| m.standard).collect();
    standard.sort_unstable();
    standard.dedup();
    let mut parents: Vec<u32> = standard.iter().map(|&c| categories::parent(c)).collect();
    parents.dedup();
    let name = |id: u32| categories::STANDARD.iter().find(|(i, _)| *i == id).map_or("", |(_, n)| *n);
    for p in parents {
        let children: Vec<u32> = standard.iter().copied().filter(|&c| c != p && categories::parent(c) == p).collect();
        let _ = write!(out, "    <category id=\"{p}\" name=\"");
        push_attr(out, name(p));
        if children.is_empty() {
            out.push_str("\" />\n");
        } else {
            out.push_str("\">\n");
            for c in children {
                let _ = write!(out, "      <subcat id=\"{c}\" name=\"");
                push_attr(out, name(c));
                out.push_str("\" />\n");
            }
            out.push_str("    </category>\n");
        }
    }
    // Custom categories, sorted by name; two mappings that land on one id are both listed
    // (observed: `7` and `007`). **Probe**: a tracker id mapped twice with one description.
    let mut custom: Vec<(u32, &str)> = map.mappings.iter().filter_map(|m| Some((m.custom?, m.desc.as_deref()?))).collect();
    custom.dedup();
    custom.sort_by_cached_key(|(id, n)| (culture_key(n), *id));
    custom.dedup();
    for (id, n) in custom {
        let _ = write!(out, "    <category id=\"{id}\" name=\"");
        push_attr(out, n);
        out.push_str("\" />\n");
    }
    out.push_str("  </categories>\n  <tags />\n</caps>");
}

/// A Newznab error document.
pub fn write_error(out: &mut String, code: u32, description: &str) {
    out.push_str(DECLARATION);
    let _ = write!(out, "<error code=\"{code}\" description=\"");
    push_attr(out, description);
    out.push_str("\" />");
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::FixedZone;

    #[test]
    fn dates() {
        let cet = FixedZone(3600);
        assert_eq!(pub_date(Timestamp(1_794_000_000), &cet), "Fri, 06 Nov 2026 22:20:00 +0100");
        assert_eq!(pub_date(Timestamp(0), &FixedZone(-5 * 3600 - 1800)), "Wed, 31 Dec 1969 18:30:00 -0530");
        assert_eq!(short_local(Timestamp(1_794_402_157), &cet), "11/11/2026 14:02:37");
    }

    #[test]
    fn escaping() {
        let mut s = String::new();
        push_text(&mut s, "a & <b> \"c\" 'd'\t\u{1}e");
        assert_eq!(s, "a &amp; &lt;b&gt; \"c\" 'd'\te");
        let mut s = String::new();
        push_attr(&mut s, "a & \"b\"\n");
        assert_eq!(s, "a &amp; &quot;b&quot;&#xA;");
    }

    #[test]
    fn mode_parameters_in_prowlarrs_order() {
        let p: Vec<String> = ["q", "season", "ep", "imdbid", "tvdbid", "rid", "tvmazeid", "tmdbid", "traktid", "doubanid"].iter().map(|s| s.to_string()).collect();
        assert_eq!(mode_params(&p, TV_ORDER), "q,season,ep,imdbid,tvdbid,rid,tvmazeid,traktid,tmdbid,doubanid");
    }

    #[test]
    fn custom_names_in_culture_order() {
        let mut names = vec!["D-Other", "D-b", "D-A", "D-a", "Anime", "D-other", "D-ab", "TV & Shows", "D-007", "Movies", "D-1a"];
        names.sort_by_cached_key(|n| culture_key(n));
        assert_eq!(names, ["Anime", "D-007", "D-1a", "D-a", "D-A", "D-ab", "D-b", "D-other", "D-Other", "Movies", "TV & Shows"]);
    }
}
