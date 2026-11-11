//! Deterministic synthetic indexer sites.
//!
//! Every site holds `total` releases, newest first. Release `i` is a pure function of the site
//! name and `i`, so two systems querying the same site see byte-identical pages. Three page
//! shapes are served: a JSON API, an HTML table, and a Torznab XML feed.

use std::fmt::Write as _;

/// Unix time of the newest release on every site. Fixed so pages never change between runs.
const NEWEST_UNIX: u64 = 1_794_000_000;
const RELEASE_SPACING_S: u64 = 1800;

pub struct Release {
    pub id: u64,
    pub title: String,
    pub size: u64,
    pub seeders: u32,
    pub leechers: u32,
    pub grabs: u32,
    pub unix: u64,
    /// Site category id: 1 = Movies, 2 = TV.
    pub cat: u32,
    pub infohash: String,
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn name_seed(site: &str) -> u64 {
    site.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

pub fn release(site: &str, i: usize) -> Release {
    let n = i as u64;
    let seed = name_seed(site);
    let h1 = splitmix(seed ^ n);
    let h2 = splitmix(h1);
    let h3 = splitmix(h2);
    Release {
        id: n + 1,
        title: format!(
            "Mock.Release.{:04}.S{:02}E{:02}.1080p.WEB-DL.DDP5.1.H.264-MOCK",
            n + 1,
            1 + (n / 20) % 30,
            1 + n % 20
        ),
        size: 1_500_000_000 + (n * 7_919_113) % 3_000_000_000,
        seeders: ((n * 37 + 11) % 900) as u32,
        leechers: ((n * 13 + 3) % 120) as u32,
        grabs: ((n * 101 + 7) % 5000) as u32,
        unix: NEWEST_UNIX - n * RELEASE_SPACING_S,
        cat: if n.is_multiple_of(3) { 1 } else { 2 },
        infohash: format!("{h1:016x}{h2:016x}{:08x}", h3 as u32),
    }
}

/// The slice of release indexes on site page `page`. `page_size == 0` means one page with all.
pub fn page_range(total: usize, page_size: usize, page: usize) -> std::ops::Range<usize> {
    if page_size == 0 {
        return if page == 0 { 0..total } else { 0..0 };
    }
    let start = page.saturating_mul(page_size).min(total);
    start..(start + page_size).min(total)
}

/// Days-since-epoch to (year, month, day), proleptic Gregorian (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `yyyy-MM-dd HH:mm:ss` in UTC.
pub fn fmt_datetime(unix: u64) -> String {
    let (y, m, d) = civil((unix / 86_400) as i64);
    let s = unix % 86_400;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// RFC 822 date in UTC, as used by RSS `pubDate`.
pub fn fmt_rfc822(unix: u64) -> String {
    const DOW: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MON: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = unix / 86_400;
    let (y, m, d) = civil(days as i64);
    let s = unix % 86_400;
    format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} +0000",
        DOW[(days % 7) as usize],
        MON[(m - 1) as usize],
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

fn fmt_size(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / 1_073_741_824.0)
}

pub fn json_page(site: &str, total: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 320 + 64);
    out.push_str("{\"data\":[");
    for (k, i) in range.enumerate() {
        let r = release(site, i);
        if k > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"name\":\"{}\",\"size\":{},\"seeders\":{},\"leechers\":{},\"completed\":{},\
             \"created_unix\":{},\"category_id\":{},\"info_hash\":\"{}\",\"freeleech\":{},\
             \"uploader\":\"mockuser{}\",\"type\":\"WEB-DL\",\"resolution\":\"1080p\"}}",
            r.id,
            r.title,
            r.size,
            r.seeders,
            r.leechers,
            r.grabs,
            r.unix,
            r.cat,
            r.infohash,
            u8::from(r.id.is_multiple_of(5)),
            r.id % 17
        );
    }
    let _ = write!(out, "],\"total\":{total}}}");
    out
}

/// An HTML listing in the style of a classic PHP tracker: a results table inside a page with
/// navigation, scripts and per-row markup noise, roughly 2 kB per row.
pub fn html_page(site: &str, total: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 2300 + 4096);
    out.push_str(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Mock Tracker :: Browse</title>\n\
         <link rel=\"stylesheet\" href=\"styles/main.css\"><script src=\"js/jquery.js\"></script>\n\
         <script>var userdata = {\"id\": 1, \"class\": 2}; function toggle(id){var e=document.getElementById(id);e.style.display=e.style.display=='none'?'':'none';}</script>\n\
         </head><body>\n<div id=\"header\"><a href=\"index.php\"><img src=\"pic/logo.png\" alt=\"Mock Tracker\"></a>\n<ul id=\"nav\">",
    );
    for item in ["Home", "Browse", "Upload", "Forums", "Top 10", "Rules", "FAQ", "Staff", "Logout"] {
        let _ = write!(out, "<li><a href=\"{}.php\">{item}</a></li>", item.to_lowercase().replace(' ', ""));
    }
    let _ = write!(
        out,
        "</ul></div>\n<div id=\"info\">Welcome back, <a href=\"userdetails.php?id=1\" class=\"logout\">mockuser</a> \
         <span class=\"ratio\">Ratio: 4.21</span></div>\n<p class=\"count\">Found {total} torrents</p>\n\
         <table id=\"torrents\" class=\"torrents\" cellspacing=\"0\"><thead><tr class=\"colhead\">\
         <td>Type</td><td>Name</td><td>DL</td><td>Files</td><td>Added</td><td>Size</td><td>Snatched</td>\
         <td>Seeders</td><td>Leechers</td><td>Uploader</td></tr></thead>\n<tbody>\n"
    );
    for i in range {
        let r = release(site, i);
        let cat_name = if r.cat == 1 { "Movies" } else { "TV" };
        let free = if r.id.is_multiple_of(5) {
            "<img class=\"pro_free\" src=\"pic/trans.gif\" alt=\"Free\" title=\"Freeleech\">"
        } else {
            ""
        };
        let _ = write!(
            out,
            "<tr class=\"torrent row{}\" id=\"t{id}\">\n\
             <td class=\"rowfollow nowrap cat\" valign=\"middle\" style=\"padding: 0px\"><a href=\"browse.php?cat={cat}\"><img class=\"cat{cat}\" src=\"pic/cattrans.gif\" alt=\"{cat_name}\" title=\"{cat_name}\"></a></td>\n\
             <td class=\"rowfollow name\" width=\"100%\" align=\"left\"><table class=\"torrentname\" width=\"100%\"><tr><td class=\"embedded\">\
             <a title=\"{title}\" href=\"details.php?id={id}&amp;hit=1\"><b>{title}</b></a> {free}<br>\
             <span class=\"subtitle\" style=\"color: #666666\">Mock subtitle line for release {id} with some descriptive padding text &ndash; 1080p / WEB-DL / H.264 / DDP 5.1</span></td>\
             <td width=\"20\" class=\"embedded\" style=\"text-align: right; \" valign=\"middle\"><a id=\"bookmark{id}\" href=\"javascript: bookmark({id},{id});\"><img class=\"delbookmark\" src=\"pic/trans.gif\" alt=\"Unbookmarked\" title=\"Bookmark\"></a></td></tr></table></td>\n\
             <td class=\"rowfollow dl\"><a class=\"download\" href=\"download.php?id={id}\"><img class=\"download\" src=\"pic/trans.gif\" style=\"padding-bottom: 2px;\" alt=\"download\" title=\"Download\"></a></td>\n\
             <td class=\"rowfollow files\"><a href=\"viewfilelist.php?id={id}\">{files}</a></td>\n\
             <td class=\"rowfollow nowrap added\"><span title=\"{date}\">{date}</span></td>\n\
             <td class=\"rowfollow size\">{size}</td>\n\
             <td class=\"rowfollow snatched\"><a href=\"viewsnatches.php?id={id}\"><b>{grabs}</b></a></td>\n\
             <td class=\"rowfollow seeders\" align=\"center\"><b><a href=\"details.php?id={id}&amp;hit=1&amp;dllist=1#seeders\">{seeders}</a></b></td>\n\
             <td class=\"rowfollow leechers\"><b><a href=\"viewpeerlist.php?id={id}\">{leechers}</a></b></td>\n\
             <td class=\"rowfollow uploader\"><i>mockuser{up}</i></td>\n</tr>\n",
            r.id % 2,
            id = r.id,
            cat = r.cat,
            title = r.title,
            files = 1 + r.id % 40,
            date = fmt_datetime(r.unix),
            size = fmt_size(r.size),
            grabs = r.grabs,
            seeders = r.seeders,
            leechers = r.leechers,
            up = r.id % 17,
        );
    }
    out.push_str(
        "</tbody></table>\n<p class=\"pager\"><a href=\"?page=0\">1</a> <a href=\"?page=1\">2</a></p>\n\
         <div id=\"footer\">Powered by MockTracker &copy; 2026 &mdash; page generated in 0.004 s</div>\n</body></html>\n",
    );
    out
}

pub fn torznab_caps() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<caps>\n  <server version=\"1.0\" title=\"Mock Torznab\"/>\n  \
     <limits max=\"100\" default=\"100\"/>\n  <searching>\n    <search available=\"yes\" supportedParams=\"q\"/>\n    \
     <tv-search available=\"yes\" supportedParams=\"q,season,ep,tvdbid\"/>\n    \
     <movie-search available=\"yes\" supportedParams=\"q,imdbid\"/>\n  </searching>\n  <categories>\n    \
     <category id=\"2000\" name=\"Movies\"><subcat id=\"2040\" name=\"HD\"/></category>\n    \
     <category id=\"5000\" name=\"TV\"><subcat id=\"5040\" name=\"HD\"/></category>\n  </categories>\n</caps>\n"
        .to_string()
}

pub fn torznab_feed(site: &str, base: &str, total: usize, offset: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 900 + 512);
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" \
         xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n<channel>\n<title>Mock Torznab</title>\n\
         <description>Mock Torznab feed</description>\n<link>{base}</link>\n\
         <torznab:response offset=\"{offset}\" total=\"{total}\"/>\n"
    );
    for i in range {
        let r = release(site, i);
        let (std_cat, sub_cat) = if r.cat == 1 { (2000, 2040) } else { (5000, 5040) };
        let _ = write!(
            out,
            "<item>\n<title>{title}</title>\n<guid isPermaLink=\"true\">{base}details/{id}</guid>\n\
             <link>{base}download/{id}.torrent</link>\n<comments>{base}details/{id}</comments>\n\
             <pubDate>{date}</pubDate>\n<size>{size}</size>\n\
             <enclosure url=\"{base}download/{id}.torrent\" length=\"{size}\" type=\"application/x-bittorrent\"/>\n\
             <torznab:attr name=\"category\" value=\"{std_cat}\"/>\n<torznab:attr name=\"category\" value=\"{sub_cat}\"/>\n\
             <torznab:attr name=\"size\" value=\"{size}\"/>\n<torznab:attr name=\"seeders\" value=\"{seeders}\"/>\n\
             <torznab:attr name=\"peers\" value=\"{peers}\"/>\n<torznab:attr name=\"grabs\" value=\"{grabs}\"/>\n\
             <torznab:attr name=\"infohash\" value=\"{hash}\"/>\n\
             <torznab:attr name=\"downloadvolumefactor\" value=\"{dlf}\"/>\n\
             <torznab:attr name=\"uploadvolumefactor\" value=\"1\"/>\n</item>\n",
            title = r.title,
            id = r.id,
            date = fmt_rfc822(r.unix),
            size = r.size,
            seeders = r.seeders,
            peers = r.seeders + r.leechers,
            grabs = r.grabs,
            hash = r.infohash,
            dlf = if r.id.is_multiple_of(5) { "0" } else { "1" },
        );
    }
    out.push_str("</channel>\n</rss>\n");
    out
}

/// A small, valid single-file torrent for release `id`.
pub fn torrent_file(site: &str, id: u64) -> Vec<u8> {
    let r = release(site, id.saturating_sub(1) as usize);
    let name = format!("{}.mkv", r.title);
    let announce = "http://127.0.0.1/announce";
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(format!("d8:announce{}:{announce}4:infod6:lengthi1048576e4:name{}:{name}", announce.len(), name.len()).as_bytes());
    out.extend_from_slice(b"12:piece lengthi262144e6:pieces80:");
    let mut h = name_seed(site) ^ id;
    for _ in 0..10 {
        h = splitmix(h);
        out.extend_from_slice(&h.to_be_bytes());
    }
    out.extend_from_slice(b"ee");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_format_correctly() {
        assert_eq!(fmt_datetime(0), "1970-01-01 00:00:00");
        assert_eq!(fmt_datetime(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(fmt_datetime(1_794_000_000), "2026-11-06 21:20:00");
        assert_eq!(fmt_rfc822(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(fmt_rfc822(1_794_000_000), "Fri, 06 Nov 2026 21:20:00 +0000");
    }

    #[test]
    fn releases_are_deterministic_and_newest_first() {
        let a = release("s", 3);
        let b = release("s", 3);
        assert_eq!(a.title, b.title);
        assert_eq!(a.infohash, b.infohash);
        assert_eq!(a.infohash.len(), 40);
        assert_ne!(release("other", 3).infohash, a.infohash);
        assert!(release("s", 0).unix > release("s", 1).unix);
    }

    #[test]
    fn paging_covers_every_release_once() {
        assert_eq!(page_range(150, 0, 0), 0..150);
        assert_eq!(page_range(150, 0, 1), 0..0);
        assert_eq!(page_range(150, 100, 0), 0..100);
        assert_eq!(page_range(150, 100, 1), 100..150);
        assert_eq!(page_range(150, 100, 2), 150..150);
    }

    #[test]
    fn json_page_is_valid_json() {
        let v: serde_json::Value = serde_json::from_str(&json_page("s", 150, 0..100)).unwrap();
        assert_eq!(v["data"].as_array().unwrap().len(), 100);
        assert_eq!(v["total"], 150);
    }

    #[test]
    fn torrent_is_well_formed_bencode_shell() {
        let t = torrent_file("s", 1);
        assert!(t.starts_with(b"d8:announce"));
        assert!(t.ends_with(b"ee"));
        let pieces_at = t.windows(10).position(|w| w == b"6:pieces80").unwrap();
        assert_eq!(t.len() - (pieces_at + 11), 80 + 2);
    }
}
