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
    rfc822_with_zone(unix, "+0000")
}

/// HTTP's IMF-fixdate (RFC 9110 5.6.7), as in a `Retry-After` header: `Sun, 06 Nov 1994 08:49:37 GMT`.
pub fn fmt_http_date(unix: u64) -> String {
    rfc822_with_zone(unix, "GMT")
}

fn rfc822_with_zone(unix: u64, zone: &str) -> String {
    const DOW: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = unix / 86_400;
    let (y, m, d) = civil(days as i64);
    let s = unix % 86_400;
    format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} {zone}",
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

/// The details page of release `id` (1-based) in the style of a classic PHP tracker, about
/// 25 kB: navigation, a details table whose "Download" row links the file at
/// `download/<id>.torrent` (`a.index`, the link a definition's `download` selector picks), a
/// description with a MediaInfo block, a file list and comments. Other links of class
/// `index` (the file list's) do not lead to the file.
pub fn details_page(site: &str, id: u64) -> String {
    let r = release(site, id.saturating_sub(1) as usize);
    let mut out = String::with_capacity(24 * 1024);
    out.push_str(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Mock Tracker :: Details</title>\n\
         <link rel=\"stylesheet\" href=\"styles/main.css\"><script src=\"js/jquery.js\"></script>\n\
         <script>var userdata = {\"id\": 1, \"class\": 2}; function toggle(id){var e=document.getElementById(id);e.style.display=e.style.display=='none'?'':'none';}</script>\n\
         </head><body>\n<div id=\"header\"><a href=\"index.php\"><img src=\"pic/logo.png\" alt=\"Mock Tracker\"></a>\n<ul id=\"nav\">",
    );
    for item in ["Home", "Browse", "Upload", "Forums", "Top 10", "Rules", "FAQ", "Staff", "Logout"] {
        let _ = write!(out, "<li><a href=\"{}.php\">{item}</a></li>", item.to_lowercase().replace(' ', ""));
    }
    let cat_name = if r.cat == 1 { "Movies" } else { "TV" };
    let _ = write!(
        out,
        "</ul></div>\n<div id=\"info\">Welcome back, <a href=\"userdetails.php?id=1\">mockuser</a> <span class=\"ratio\">Ratio: 4.21</span></div>\n\
         <h1 id=\"top\">{title}</h1>\n<table class=\"details\" width=\"100%\" cellspacing=\"0\" cellpadding=\"5\">\n\
         <tr><td class=\"rowhead\">Download</td><td class=\"heading\"><a class=\"index\" href=\"download/{id}.torrent\">{title}.torrent</a> \
         <a class=\"bookmark\" href=\"bookmarks.php?op=add&amp;id={id}\">Bookmark</a></td></tr>\n\
         <tr><td class=\"rowhead\">Info hash</td><td><tt>{hash}</tt></td></tr>\n\
         <tr><td class=\"rowhead\">Type</td><td><a href=\"browse.php?cat={cat}\">{cat_name}</a></td></tr>\n\
         <tr><td class=\"rowhead\">Size</td><td>{size} ({bytes} bytes)</td></tr>\n\
         <tr><td class=\"rowhead\">Added</td><td>{date}</td></tr>\n\
         <tr><td class=\"rowhead\">Peers</td><td>{seeders} seeder(s), {leechers} leecher(s) = {peers} peer(s) total</td></tr>\n\
         <tr><td class=\"rowhead\">Snatched</td><td><a href=\"viewsnatches.php?id={id}\">{grabs} time(s)</a></td></tr>\n\
         <tr><td class=\"rowhead\">Uploader</td><td><a href=\"userdetails.php?id={up}\">mockuser{up}</a></td></tr>\n\
         <tr><td class=\"rowhead\">Files</td><td><a class=\"index\" href=\"details.php?id={id}&amp;filelist=1#filelist\">[See full list]</a></td></tr>\n\
         </table>\n<div class=\"description\"><h2>Description</h2>\n<p>Mock description of release {id}: an episode of a mock series, \
         encoded from the web source without changes to picture or sound. Subtitles in English, French, German and Spanish.</p>\n<pre class=\"mediainfo\">",
        title = r.title,
        id = r.id,
        hash = r.infohash,
        cat = r.cat,
        size = fmt_size(r.size),
        bytes = r.size,
        date = fmt_datetime(r.unix),
        seeders = r.seeders,
        leechers = r.leechers,
        peers = r.seeders + r.leechers,
        grabs = r.grabs,
        up = r.id % 17,
    );
    for (k, v) in [
        ("Format", "Matroska"),
        ("Format version", "Version 4"),
        ("Overall bit rate mode", "Variable"),
        ("Overall bit rate", "5 712 kb/s"),
        ("Frame rate", "23.976 (24000/1001) FPS"),
        ("Writing application", "mkvmerge v80.0 ('Roundabout') 64-bit"),
        ("Video format", "AVC"),
        ("Format profile", "High@L4"),
        ("Width", "1 920 pixels"),
        ("Height", "1 080 pixels"),
        ("Display aspect ratio", "16:9"),
        ("Color space", "YUV"),
        ("Chroma subsampling", "4:2:0"),
        ("Bit depth", "8 bits"),
        ("Audio format", "E-AC-3"),
        ("Channel(s)", "6 channels"),
        ("Channel layout", "L R C LFE Ls Rs"),
        ("Sampling rate", "48.0 kHz"),
        ("Compression mode", "Lossy"),
        ("Text", "UTF-8 / SubRip (en, fr, de, es)"),
    ] {
        let _ = writeln!(out, "{k:<40}: {v}");
    }
    out.push_str("</pre></div>\n<h2 id=\"filelist\">Files</h2>\n<table class=\"filelist\"><tr><td class=\"colhead\">Path</td><td class=\"colhead\">Size</td></tr>\n");
    for f in 1..=30 {
        let _ =
            writeln!(out, "<tr><td>{}/{}.part{f:02}.rar</td><td>{}</td></tr>", r.title, r.title, fmt_size(r.size / 30));
    }
    out.push_str("</table>\n<h2>Comments</h2>\n");
    for c in 1..=25u64 {
        let _ = write!(
            out,
            "<div class=\"comment\" id=\"c{c}\"><table class=\"main\" width=\"100%\"><tr><td class=\"colhead\">\
             <a href=\"userdetails.php?id={u}\">mockuser{u}</a> <span class=\"date\">{date}</span> \
             <a href=\"comment.php?action=quote&amp;cid={c}\">Quote</a> <a href=\"report.php?type=comment&amp;id={c}\">Report</a></td></tr>\n\
             <tr><td class=\"text\"><img class=\"avatar\" src=\"pic/default_avatar.png\" alt=\"avatar\" width=\"100\"> \
             Thanks for the upload! Picture and sound are fine here, the subtitles are in sync. Seeding for a while; \
             comment {c} of release {id}, padded to the length of a typical comment on such a page.</td></tr></table></div>\n",
            u = (r.id + c) % 23,
            date = fmt_datetime(r.unix + c * 600),
            id = r.id,
        );
    }
    out.push_str("<div id=\"footer\">Powered by MockTracker &copy; 2026 &mdash; page generated in 0.006 s</div>\n</body></html>\n");
    out
}

/// Titles of the UNIT3D-style pages: spaced, accented, Cyrillic, Japanese and entity-bearing
/// ones in turn (`{id}` is the release id), as real sites mix them.
const UNIT3D_TITLES: [&str; 6] = [
    "Mock Show S{s:02}E{e:02} 1080p WEB-DL DDP5.1 H.264-MOCK",
    "Amélie.{id}.2001.1080p.BluRay.DTS.x264-MÖCK",
    "Die Brücke {id} (2024) [1080p] [WEB-DL] & Extras",
    "Мок Сериал {id} / Mock Series [S{s:02}] (2024) WEB-DLRip 720p",
    "モック 劇場版 {id} 2024 BDRip 1080p",
    "Tom & Jerry's Show {id} 2024 2160p UHD BluRay REMUX HDR",
];

/// What a UNIT3D-style site shows for release `r`: title, category id (1 to 6), size text.
fn unit3d_view(r: &Release) -> (String, u64, String) {
    let n = r.id - 1;
    let title = UNIT3D_TITLES[(r.id % 6) as usize]
        .replace("{id}", &r.id.to_string())
        .replace("{s:02}", &format!("{:02}", 1 + (n / 20) % 30))
        .replace("{e:02}", &format!("{:02}", 1 + n % 20));
    let size = if r.id.is_multiple_of(4) {
        format!("{:.1} MiB", (r.size % 1_000_000_000) as f64 / 1_048_576.0)
    } else {
        format!("{:.2} GiB", r.size as f64 / 1_073_741_824.0)
    };
    (title, 1 + r.id % 6, size)
}

/// "5 hours ago" for a release `age_s` seconds old, as UNIT3D prints it.
fn ago(age_s: u64) -> String {
    let (n, unit) = match age_s {
        0..60 => (age_s, "second"),
        60..3600 => (age_s / 60, "minute"),
        3600..86_400 => (age_s / 3600, "hour"),
        86_400..2_592_000 => (age_s / 86_400, "day"),
        _ => (age_s / 2_592_000, "month"),
    };
    let n = n.max(1);
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn html_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            c => out.push(c),
        }
    }
}

/// A torrent list in the style of a UNIT3D site's HTML (Laravel, Bootstrap, icon fonts and SVG):
/// a long head of metadata, styles and scripts whose text holds `<` and `</`, comments, inline
/// SVG in every row, unquoted and single-quoted attributes, non-ASCII and entity-bearing titles,
/// relative dates and binary size units. Roughly 2.2 kB per row; links root-relative.
pub fn html_page_unit3d(site: &str, total: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 2300 + 8192);
    out.push_str(
        "<!DOCTYPE html>\n<html lang=en data-theme='dark'>\n<head>\n<meta charset=utf-8>\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"csrf-token\" content=\"mOcKt0k3nAbCdEfGhIjKlMnOpQrStUvWxYz0123456\">\n\
         <meta property=\"og:title\" content=\"Torrents &ndash; MockHD\">\n<title>Torrents - MockHD</title>\n\
         <link rel=icon type=image/png href=\"/favicon.png\">\n<link rel=preload href=\"/fonts/inter.woff2\" as=font crossorigin>\n\
         <link rel=\"stylesheet\" href=\"/build/app.css?id=6f1c2e\">\n\
         <style>.torrent-row:hover{background:#222}.badge-extra>i{margin-right:2px}td.torrent-listings-size{white-space:nowrap}\n\
         @media (max-width:768px){.torrent-listings-poster{display:none}}</style>\n\
         <!-- Global site tag --><script async src=\"/js/gtag.js?id=MOCK-1\"></script>\n\
         <script>window.__INITIAL_STATE__ = {\"user\":{\"id\":1,\"username\":\"mockuser\",\"group\":\"Power User\"},\"locale\":\"en\",\"chat\":{\"enabled\":true}};\n\
         function esc(s){return s.replace(/</g,'&lt;').replace(/>/g,'&gt;');}\n\
         if (window.innerWidth < 768 && document.cookie.indexOf('mobile=1') < 0) { document.write('<div class=\"mobile-hint\"></div>'); }\n\
         var tpl = '<a href=\"#\">x</a></div>'; // </span> in a string\n</script>\n\
         </head>\n<body class=\"theme-dark\">\n<div id=app>\n<header><nav class=\"top-nav\" aria-label=\"Main\">\n<ul class=top-nav__main-menus>\n",
    );
    for (href, item, icon) in [
        ("", "Home", "house"),
        ("torrents", "Torrents", "magnet"),
        ("requests", "Requests", "hands-helping"),
        ("forums", "Forums", "comments"),
        ("wikis", "Wiki", "book"),
        ("rss", "RSS", "rss"),
        ("users/mockuser", "Profile", "user"),
    ] {
        let _ = writeln!(
            out,
            "<li class='top-nav__dropdown'><a class=\"top-nav__link\" href=\"/{href}\"><i class=\"fa-solid fa-{icon}\"></i> {item}</a></li>"
        );
    }
    let _ = write!(
        out,
        "</ul>\n<div class=ratio-bar><span title=\"Ratio\"><i class=\"fas fa-sync-alt\"></i> 4.21</span> &middot; \
         <span title=Buffer>1.2&nbsp;TiB</span></div></nav></header>\n<main>\n\
         <section class=\"panelV2\"><h2 class=panel__heading>Torrents</h2>\n\
         <form class=form action=\"/torrents\" method=GET><input class=form__text type=search name=name value='' placeholder=\"Name\">\
         <select name=\"categories[]\" multiple><option value=1>Movies</option><option value=2 selected>TV</option><option value=3>Music</option></select>\
         <input type=checkbox name=free[] value=100 id=free100><label for=free100>100% Free</label><button type=submit>Search</button></form>\n\
         <p class=\"results-count\">Showing {} of {total} results</p>\n<div class=data-table-wrapper>\n\
         <table class=\"data-table torrent-search--list__results\" id=torrent-list-table>\n<thead><tr>\
         <th class=torrent-listings-poster></th><th class=torrent-listings-format>Format</th><th>Name</th><th></th>\
         <th>Size</th><th title=Seeders><i class=\"fas fa-arrow-up\"></i></th><th title=Leechers><i class=\"fas fa-arrow-down\"></i></th>\
         <th title=Completed><i class=\"fas fa-check\"></i></th><th>Age</th></tr></thead>\n<tbody>\n",
        range.len()
    );
    for i in range {
        let r = release(site, i);
        let (title, cat, size) = unit3d_view(&r);
        let age = ago(NEWEST_UNIX + 3 * 3600 - r.unix);
        let mut t = String::new();
        html_escape(&title, &mut t);
        let _ = write!(
            out,
            "<tr class=\"torrent-search--list__row{}\" data-torrent-id=\"{id}\" data-category-id='{cat}'>\n\
             <td class=torrent-listings-poster><img class=torrent-search--list__poster-img data-src=\"https://image.mock.invalid/t/p/w92/{hash}.jpg\" src=\"/img/blank.gif\" loading=lazy alt=\"\"></td>\n\
             <td class=torrent-listings-format><a href=\"/categories/{cat}\"><i class=\"fas fa-{icon} torrent-icon\" title=\"{catname}\"></i></a>\
             <span class=\"badge-extra torrent-listings-type\">{kind}</span><span class=torrent-listings-resolution>{res}</span></td>\n\
             <td class=torrent-listings-overview>\n<a class=\"view-torrent torrent-search--list__name\" href=\"/torrents/{id}\"{titleattr}>{t}</a>\n",
            if r.id.is_multiple_of(7) { " torrent-search--list__sticky-row" } else { "" },
            id = r.id,
            hash = &r.infohash[..12],
            icon = ["film", "tv-retro", "tv", "music", "book", "gamepad"][(cat - 1) as usize],
            catname = ["Movies", "TV", "TV HD", "Music", "E-Books", "Games"][(cat - 1) as usize],
            kind = ["WEB-DL", "Remux", "Encode", "WEBRip", "HDTV", "Full Disc"][(r.id % 6) as usize],
            res = ["1080p", "2160p", "720p", "1080i", "576p", "Other"][(r.id % 6) as usize],
            titleattr = if r.id.is_multiple_of(2) { format!(" title=\"{t}\"") } else { String::new() },
        );
        let _ = write!(
            out,
            "<span class=torrent-listings-uploader><i class=\"fas fa-upload\"></i> by <a href=\"/users/mockuser{up}\">mockuser{up}</a></span>\n\
             <span class=genres>Action, Science Fiction &amp; Drama</span>\n",
            up = r.id % 17
        );
        if r.id.is_multiple_of(3) {
            let _ = writeln!(
                out,
                "<a class=\"meta-id-tag\" href=\"https://www.imdb.com/title/tt{:07}/\" target=_blank>IMDB</a>",
                133_093 + r.id
            );
        }
        if r.id.is_multiple_of(5) {
            out.push_str("<span class=\"torrent-listings-freeleech\" title='100% Free'><i class=\"fas fa-star text-gold\"></i></span>\n");
        } else if r.id % 5 == 2 {
            out.push_str("<span class=\"badge-50\" title=\"50% Free\"><i class=\"fas fa-star-half\"></i> 50%</span>\n");
        }
        if r.id.is_multiple_of(11) {
            out.push_str("<span class=torrent-listings-double-upload><i class=\"fas fa-gem\" title=\"Double Upload\"></i></span>\n");
        }
        let _ = write!(
            out,
            "<!-- tmdb:{tmdb} -->\n</td>\n\
             <td class=torrent-listings-download><a class=\"form__standard-icon-button\" href=\"/site/{site}/download.php?id={id}&amp;rsskey=mockrsskey\" title='Download'>\
             <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\" width=14 height=14><path fill=currentColor d=\"M288 32c0-17.7-14.3-32-32-32s-32 14.3-32 32V274.7l-73.4-73.4c-12.5-12.5-32.8-12.5-45.3 0s-12.5 32.8 0 45.3l128 128c12.5 12.5 32.8 12.5 45.3 0l128-128c12.5-12.5 12.5-32.8 0-45.3s-32.8-12.5-45.3 0L288 274.7V32zM64 352c-35.3 0-64 28.7-64 64v32c0 35.3 28.7 64 64 64H448c35.3 0 64-28.7 64-64V416c0-35.3-28.7-64-64-64H346.5l-45.3 45.3c-25 25-65.5 25-90.5 0L165.5 352H64z\"/></svg></a></td>\n\
             <td class=torrent-listings-size><span class=text-info>{size}</span></td>\n\
             <td class=torrent-listings-seeds><a href=\"/torrents/{id}/peers\"><span class='text-green'>{seeders}</span></a></td>\n\
             <td class=torrent-listings-leeches><a href=\"/torrents/{id}/peers\"><span class='text-red'>{leechers}</span></a></td>\n\
             <td class=torrent-listings-completed><a href=\"/torrents/{id}/history\"><span class=text-orange>{grabs} times</span></a></td>\n\
             <td class=torrent-listings-age><time datetime=\"{iso}\" title=\"{date}\">{age}</time></td>\n</tr>\n",
            tmdb = 600 + r.id,
            id = r.id,
            seeders = r.seeders,
            leechers = r.leechers,
            grabs = r.grabs,
            iso = fmt_datetime(r.unix).replace(' ', "T") + "+00:00",
            date = fmt_datetime(r.unix),
        );
    }
    out.push_str(
        "</tbody>\n</table>\n</div>\n<nav class=pagination aria-label=\"Pagination\"><ul>\
         <li class=\"pagination__previous\"><span>&laquo; Previous</span></li><li><a href=\"?page=2\">2</a></li>\
         <li class=pagination__next><a href=\"?page=2\" rel=next>Next &raquo;</a></li></ul></nav>\n</section>\n</main>\n\
         <footer class=footer><p>MockHD &copy; 2026 &mdash; Powered by a UNIT3D-style mock</p></footer>\n</div>\n\
         <script src=\"/build/app.js?id=9a8b7c\" defer></script>\n<script>document.querySelectorAll('[data-src]').forEach(function(e){e.src=e.dataset.src;});</script>\n\
         </body>\n</html>\n",
    );
    out
}

/// JSON text as PHP's `json_encode` writes it by default: `/` and every non-ASCII character
/// escaped (`é`, surrogate pairs above the BMP).
fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii() && c >= ' ' => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{u:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// A UNIT3D API answer (`api/torrents/filter`): JSON:API-style rows with nested attributes,
/// nulls, booleans, a file list, escaped slashes and Unicode escapes, then links and meta.
/// `base` is the site's address (`http://host/site/<name>/`). Roughly 1.4 kB per row.
pub fn json_page_unit3d(site: &str, base: &str, total: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 1500 + 512);
    out.push_str("{\"data\":[");
    let first = range.start;
    let count = range.len();
    for (k, i) in range.enumerate() {
        let r = release(site, i);
        let (title, cat, _) = unit3d_view(&r);
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"type\":\"torrent\",\"id\":\"{}\",\"attributes\":{{\"meta\":{{\"poster\":", r.id);
        json_str(&format!("https://image.mock.invalid/t/p/w92/{}.jpg", &r.infohash[..12]), &mut out);
        out.push_str(",\"genres\":\"Action, Science Fiction, TV Movie\"},\"name\":");
        json_str(&title, &mut out);
        let _ = write!(
            out,
            ",\"release_year\":{},\"category\":\"{}\",\"category_id\":{cat},\"type\":\"{}\",\"resolution\":\"{}\",\"media_info\":null,\"bd_info\":null,\"description\":",
            2000 + r.id % 26,
            ["Movies", "TV", "TV HD", "Music", "E-Books", "Games"][(cat - 1) as usize],
            ["WEB-DL", "Remux", "Encode", "WEBRip", "HDTV", "Full Disc"][(r.id % 6) as usize],
            ["1080p", "2160p", "720p", "1080i", "576p", "Other"][(r.id % 6) as usize],
        );
        json_str(
            &format!(
                "[center][b]{title}[/b][/center]\r\nLine \"two\" with café, naïve and 😀\r\n[url=https://mock.invalid/x]link[/url]"
            ),
            &mut out,
        );
        let files = 1 + r.id % 4;
        let _ = write!(out, ",\"info_hash\":\"{}\",\"size\":{},\"num_file\":{files},\"files\":[", r.infohash, r.size);
        for f in 0..files {
            if f > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"index\":{f},\"name\":");
            json_str(&format!("{title}.part{f}.mkv"), &mut out);
            let _ = write!(out, ",\"size\":{}}}", r.size / files);
        }
        let free = ["0%", "25%", "50%", "75%", "100%"][(r.id % 5) as usize];
        let _ = write!(
            out,
            "],\"freeleech\":\"{free}\",\"double_upload\":{},\"refundable\":false,\"internal\":{},\"featured\":{},\"personal_release\":false,\
             \"uploader\":\"mockuser{}\",\"seeders\":{},\"leechers\":{},\"times_completed\":{},\"tmdb_id\":{},\"imdb_id\":{},\"tvdb_id\":{},\
             \"mal_id\":0,\"igdb_id\":0,\"created_at\":\"{}.000000Z\",\"download_link\":",
            r.id.is_multiple_of(11),
            u8::from(r.id.is_multiple_of(9)),
            r.id.is_multiple_of(23),
            r.id % 17,
            r.seeders,
            r.leechers,
            r.grabs,
            600 + r.id,
            if r.id.is_multiple_of(3) { 133_093 + r.id } else { 0 },
            if cat == 2 || cat == 3 { 121_361 + r.id } else { 0 },
            fmt_datetime(r.unix).replace(' ', "T"),
        );
        json_str(&format!("{base}download/{}.torrent?rsskey=mockrsskey", r.id), &mut out);
        out.push_str(",\"magnet_link\":null,\"details_link\":");
        json_str(&format!("{base}torrents/{}", r.id), &mut out);
        out.push_str("}}");
    }
    let per = count.max(1);
    out.push_str("],\"links\":{\"first\":");
    json_str(&format!("{base}api/torrents/filter?page=1"), &mut out);
    let _ = write!(
        out,
        ",\"last\":null,\"prev\":null,\"next\":null}},\"meta\":{{\"current_page\":{},\"from\":{},\"last_page\":{},\"per_page\":{per},\"to\":{},\"total\":{total}}}}}",
        first / per + 1,
        first + 1,
        total.div_ceil(per),
        first + count,
    );
    out
}

/// An AvistaZ-family API answer (`api/v1/jackett/torrents`): `data` with one object per
/// torrent, the fields Prowlarr's `AvistazRelease` reads and the others the site sends (`id`,
/// `release_title`, `format`), links absolute under `base` with slashes escaped as PHP's
/// `json_encode` writes them; movies and TV shows of four qualities, every fourth freeleech,
/// one or two audio languages. Roughly 0.75 kB per torrent.
pub fn json_page_avistaz(site: &str, base: &str, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 800 + 64);
    out.push_str("{\"data\":[");
    for (k, i) in range.enumerate() {
        let r = release(site, i);
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"id\":{},\"url\":", r.id);
        json_str(&format!("{base}torrent/{}-{}", r.id, r.title.to_lowercase().replace('.', "-")), &mut out);
        out.push_str(",\"download\":");
        json_str(&format!("{base}download/{}.torrent", r.id), &mut out);
        let (kind, cat) = if r.cat == 2 { ("TV-Show", "2") } else { ("Movie", "1") };
        let _ = write!(
            out,
            ",\"category\":{{\"{cat}\":\"{}\"}},\"movie_tv\":{{\"imdb\":\"tt{:07}\",\"tmdb\":\"{}\",\"tvdb\":{}}},\"created_at_iso\":\"{}+00:00\",\"file_name\":",
            if cat == "2" { "TV" } else { "Movie" },
            100_000 + r.id * 7,
            600 + r.id,
            // Texts, as Prowlarr's `AvistazIdInfo` reads them (a number fails its search).
            if cat == "2" { format!("\"{}\"", 121_361 + r.id) } else { "null".into() },
            fmt_datetime(r.unix).replace(' ', "T"),
        );
        json_str(&r.title, &mut out);
        out.push_str(",\"release_title\":");
        json_str(&r.title.replace('.', " "), &mut out);
        let _ = write!(
            out,
            ",\"info_hash\":\"{}\",\"leech\":{},\"completed\":{},\"seed\":{},\"file_size\":{},\"file_count\":{},\"download_multiply\":{},\"upload_multiply\":1,\
             \"video_quality\":\"{}\",\"type\":\"{kind}\",\"format\":\"MKV\",\"audio\":[{{\"id\":1,\"language\":\"English\"}}{}],\"subtitle\":[{{\"id\":1,\"language\":\"English\"}}]}}",
            r.infohash,
            r.leechers,
            r.grabs,
            r.seeders,
            r.size,
            1 + i % 7,
            if i % 4 == 0 { "0" } else { "1" },
            ["1080p", "720p", "2160p", "SD"][i % 4],
            if i % 3 == 0 { ",{\"id\":9,\"language\":\"Korean\"}" } else { "" },
        );
    }
    out.push_str("]}");
    out
}

/// A TorrentDay answer (`t.json`): a JSON list of torrents, the fields Prowlarr's reader
/// converts (`t`, `name`, `c`, `size`, `files`, `completed`, `seeders`, `leechers`, `ctime`,
/// `imdb-id`, `download-multiplier`) and two it does not (`tags`, `comments`), as the recorded
/// rows (`compare_native::torrentday::torrent`); movies and TV shows of two of the site's
/// categories each, every fourth freeleech and every fourth after it half, the IMDb id on movies
/// only. No links: the tracker builds them from `t`. Roughly 0.25 kB per torrent.
pub fn json_page_torrentday(site: &str, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 280 + 2);
    out.push('[');
    for (k, i) in range.enumerate() {
        let r = release(site, i);
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"t\":{},\"name\":", r.id);
        json_str(&r.title.replace('.', " "), &mut out);
        let c = match (r.cat, i % 2) {
            (1, 0) => 11,
            (1, _) => 96,
            (_, 0) => 7,
            _ => 34,
        };
        let imdb = if r.cat == 1 { format!("tt{:07}", 100_000 + r.id * 7) } else { String::new() };
        let factor = ["0", "1", "0.5", "1"][i % 4];
        let _ = write!(
            out,
            ",\"c\":{c},\"size\":{},\"files\":{},\"completed\":{},\"seeders\":{},\"leechers\":{},\"ctime\":{},\"imdb-id\":\"{imdb}\",\"download-multiplier\":{factor},\"tags\":\"\",\"comments\":{}}}",
            r.size,
            1 + i % 7,
            r.grabs,
            r.seeders,
            r.leechers,
            r.unix,
            i % 5,
        );
    }
    out.push(']');
    out
}

/// The film of torrent `i` on a PassThePopcorn-style site: films hold 3, 2, 1 and 4 torrents in
/// turn (10 torrents in 4 films), as a search groups a film's encodes together.
pub fn ptp_film(i: usize) -> usize {
    const IN_CYCLE: [usize; 10] = [0, 0, 0, 1, 1, 2, 3, 3, 3, 3];
    i / 10 * 4 + IN_CYCLE[i % 10]
}

/// A PassThePopcorn API answer (`torrents.php?action=advanced&json=noredirect`): films
/// with their torrents, every field of the shape Prowlarr reads (`PassThePopcornResponse`),
/// numbers as texts where the site sends texts, the freeleech kinds, golden and checked flags,
/// tags and covers. A film of the range's first or last torrent may hold only part of its
/// torrents. Roughly 0.5 kB per torrent.
pub fn json_page_ptp(site: &str, total: usize, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(range.len() * 600 + 256);
    let _ = write!(
        out,
        "{{\"TotalResults\":\"{total}\",\"Page\":\"{}\",\"Movies\":[",
        range.start / range.len().max(1) + 1
    );
    let mut film: Option<usize> = None;
    for i in range {
        let r = release(site, i);
        let f = ptp_film(i);
        if film != Some(f) {
            if film.is_some() {
                out.push_str("]},");
            }
            film = Some(f);
            let n = f as u64;
            let _ = write!(
                out,
                "{{\"GroupId\":\"{}\",\"CategoryId\":\"{}\",\"Title\":",
                40_000 + n,
                ["1", "1", "1", "2", "3", "6"][f % 6]
            );
            json_str(&format!("Mock Film {:04}", n + 1), &mut out);
            let _ = write!(out, ",\"Year\":\"{}\",\"Cover\":", 1960 + n % 66);
            json_str(&format!("https://ptpimg.mock.invalid/{:x}.jpg", r.unix ^ n), &mut out);
            let _ = write!(
                out,
                ",\"Tags\":[\"{}\",\"{}\"],\"ImdbId\":\"{:07}\",\"Torrents\":[",
                ["drama", "comedy", "thriller", "horror", "documentary"][f % 5],
                ["crime", "romance", "science.fiction", "animation"][f % 4],
                100_000 + n * 7
            );
        } else {
            out.push(',');
        }
        let resolution = ["1080p", "720p", "2160p", "576p"][i % 4];
        let _ = write!(
            out,
            "{{\"Id\":{},\"Quality\":\"{}\",\"Source\":\"{}\",\"Container\":\"MKV\",\"Codec\":\"{}\",\"Resolution\":\"{resolution}\",\
             \"Scene\":{},\"Size\":\"{}\",\"UploadTime\":\"{}\",\"RemasterTitle\":\"{}\",\"Snatched\":\"{}\",\"Seeders\":\"{}\",\
             \"Leechers\":\"{}\",\"ReleaseName\":",
            r.id,
            if resolution == "576p" { "Standard Definition" } else { "High Definition" },
            ["Blu-ray", "WEB", "Blu-ray", "DVD"][i % 4],
            ["x264", "x264", "x265", "XviD"][i % 4],
            r.id.is_multiple_of(4),
            r.size,
            fmt_datetime(r.unix),
            if r.id.is_multiple_of(6) { "Director's Cut" } else { "" },
            r.grabs,
            r.seeders,
            r.leechers
        );
        json_str(
            &format!(
                "Mock.Film.{:04}.{}.{resolution}.{}.{}-MOCK",
                f + 1,
                1960 + f % 66,
                ["BluRay", "WEB-DL", "BluRay", "DVDRip"][i % 4],
                ["x264", "x264", "x265", "XviD"][i % 4]
            ),
            &mut out,
        );
        let free = match r.id % 7 {
            0 => "\"Freeleech\"",
            3 => "\"Half Leech\"",
            5 => "\"Neutral Leech\"",
            _ => "null",
        };
        let _ = write!(
            out,
            ",\"Checked\":{},\"GoldenPopcorn\":{},\"FreeleechType\":{free}}}",
            !r.id.is_multiple_of(9),
            r.id.is_multiple_of(5)
        );
    }
    if film.is_some() {
        out.push_str("]}");
    }
    out.push_str("],\"AuthKey\":\"mockauthkey\",\"PassKey\":\"mockpasskey\"}");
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

/// The topics a 1TamilMV-style site's search API (`search/api/search.php`) answers for the term
/// `q`: `total` of them, newest first, in the shape the forum's API has (`results[]` with `tid`,
/// `title`, `starter_role`, `forum`). The ids come from the term, so that a new term asks for topic
/// pages no earlier search read (the tracker keeps a topic's releases between searches), below
/// 2^31 (the forum's ids are 32-bit), and every title holds the term (the tracker keeps only releases whose titles hold each of its words).
pub fn tamilmv_search(q: &str, total: usize) -> String {
    let first = 10_000 + splitmix(name_seed(q)) % 10_000_000 * 32;
    let mut out = String::with_capacity(total * 120 + 40);
    out.push_str("{\"results\":[");
    for k in 0..total as u64 {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"tid\":{},\"title\":", first + k);
        json_str(&format!("{q} Movie {k} (2026) Tamil TRUE WEB-DL"), &mut out);
        out.push_str(",\"starter_role\":\"Uploader\",\"forum\":\"Tamil New Movies\"}");
    }
    let _ = write!(out, "],\"total\":{total},\"page\":1}}");
    out
}

/// The page of a 1TamilMV-style topic, asked as `index.php?/forums/topic/<tid>-<slug>/`: Invision's
/// page as the tracker reads it (a breadcrumb to a movies forum, the first post's
/// `time[datetime]`, a heading and a `.torrent` attachment with its magnet for each of three
/// qualities), the releases titled from the slug. None for any other query. Roughly 2.5 kB.
pub fn tamilmv_topic(query: &str) -> Option<String> {
    let topic = query.strip_prefix("/forums/topic/")?.trim_end_matches('/');
    let (tid, slug) = topic.split_once('-')?;
    let tid: u64 = tid.parse().ok()?;
    let title = slug.replace('-', " ");
    let mut post = String::new();
    for (j, (quality, size)) in [("1080p", "2.5GB"), ("720p", "1.4GB"), ("480p", "700MB")].into_iter().enumerate() {
        let id = tid * 4 + j as u64;
        let _ = write!(
            post,
            "<p><strong><span style=\"font-size:18px;\">{title} - {quality} - [{size}]</span></strong><br>\n\
             <a class=\"ipsAttachLink\" data-fileext=\"torrent\" href=\"/applications/core/interface/file/attachment.php?id={id}\" rel=\"\">\
             www.1TamilMV.bench - {title} - {quality} - {size}.torrent</a><br>\n\
             <a href=\"magnet:?xt=urn:btih:{hash:040X}&amp;dn=x&amp;tr=udp%3A%2F%2Ftracker.test%3A80\" rel=\"external nofollow\"><img alt=\"\" src=\"/magnet.png\"> MAGNET</a></p>\n",
            hash = u128::from(splitmix(id)) << 96 | u128::from(id),
        );
    }
    Some(format!(
        "<!DOCTYPE html>\n<html><head><title>{title} - Tamil New Movies - 1TamilMV</title></head><body>\n\
         <nav class=\"ipsBreadcrumb\" data-role=\"breadcrumbList\"><ul><li><a href=\"/\">Home</a></li><li><a href=\"/index.php?/forums/forum/11-tamil-new-movies/\">Tamil New Movies</a></li></ul></nav>\n\
         <h1 class=\"ipsType_pageTitle\">{title}</h1>\n<article class=\"cPost\"><div class=\"ipsComment_meta\"><time datetime=\"{date}\" title=\"{date}\">Posted</time></div>\n\
         <div class=\"cPost_contentWrap\"><div data-role=\"commentContent\" class=\"ipsType_richText\">\n{post}</div></div></article>\n\
         <article class=\"cPost\"><time datetime=\"2026-12-01T00:00:00Z\">Reply</time><div data-role=\"commentContent\"><p>Thanks!</p></div></article>\n</body></html>\n",
        date = format!("{}Z", fmt_datetime(NEWEST_UNIX - tid % 32 * 3600).replace(' ', "T")),
    ))
}

/// A valid single-file torrent for release `id`: four pieces (about 260 bytes) by default, or
/// exactly `size` bytes when given and above about 300 (more pieces, with a `comment` taking up
/// the last few bytes), for grabs of a realistic size. Its `length` always matches its piece count.
pub fn torrent_file(site: &str, id: u64, size: Option<usize>) -> Vec<u8> {
    let r = release(site, id.saturating_sub(1) as usize);
    let name = format!("{}.mkv", r.title);
    let announce = "http://127.0.0.1/announce";
    let head = format!("d8:announce{}:{announce}", announce.len());
    const PIECE: u64 = 262_144;
    let info = |pieces: usize| {
        format!(
            "4:infod6:lengthi{}e4:name{}:{name}12:piece lengthi{PIECE}e6:pieces{}:",
            pieces as u64 * PIECE,
            name.len(),
            pieces * 20
        )
    };
    let len_without_comment = |pieces: usize| head.len() + info(pieces).len() + pieces * 20 + 2;
    let digits = |n: usize| n.to_string().len();
    let (pieces, comment) = match size {
        None => (4, None),
        Some(size) => {
            // A comment entry is `7:comment<n>:` and n bytes.
            let fits = |p: usize| -> Option<Option<usize>> {
                let left = size.checked_sub(len_without_comment(p))?;
                if left == 0 {
                    return Some(None);
                }
                (1..=7).find_map(|k| left.checked_sub(10 + k).filter(|&n| digits(n) == k)).map(Some)
            };
            (1..=size / 20).rev().find_map(|p| fits(p).map(|c| (p, c))).unwrap_or((1, None))
        }
    };
    let mut out = Vec::with_capacity(len_without_comment(pieces) + comment.map_or(0, |n| 10 + digits(n) + n));
    out.extend_from_slice(head.as_bytes());
    if let Some(n) = comment {
        out.extend_from_slice(format!("7:comment{n}:").as_bytes());
        out.resize(out.len() + n, b'.');
    }
    out.extend_from_slice(info(pieces).as_bytes());
    let mut h = name_seed(site) ^ id;
    let start = out.len();
    while out.len() < start + pieces * 20 {
        h = splitmix(h);
        out.extend_from_slice(&h.to_be_bytes());
    }
    out.truncate(start + pieces * 20);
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
        assert_eq!(fmt_http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT", "RFC 9110's own example");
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

    /// The AvistaZ page: `data` of the range's torrents, links under the base, the fields of each
    /// kind Prowlarr's reader takes (texts, whole numbers, an object of texts, language lists).
    #[test]
    fn avistaz_page_holds_the_fields_prowlarr_reads() {
        let v: serde_json::Value = serde_json::from_str(&json_page_avistaz("s", "http://h:1/", 0..50)).unwrap();
        let rows = v["data"].as_array().unwrap();
        assert_eq!(rows.len(), 50);
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(r["download"], format!("http://h:1/download/{}.torrent", i + 1));
            assert!(r["url"].as_str().unwrap().starts_with("http://h:1/torrent/"));
            assert!(
                r["file_size"].as_i64().unwrap() > 0
                    && r["seed"].is_i64()
                    && r["leech"].is_i64()
                    && r["completed"].is_i64()
            );
            assert!(["Movie", "TV-Show"].contains(&r["type"].as_str().unwrap()));
            assert!(r["category"].as_object().unwrap().values().all(serde_json::Value::is_string));
            assert!(r["created_at_iso"].as_str().unwrap().ends_with("+00:00"));
            assert_eq!(r["audio"][0]["language"], "English");
            assert!(
                ["imdb", "tmdb", "tvdb"].iter().all(|k| r["movie_tv"][k].is_string() || r["movie_tv"][k].is_null())
            );
        }
        assert_eq!(rows.iter().filter(|r| r["download_multiply"] == 0).count(), 13);
        assert!(json_page_avistaz("s", "http://h:1/", 0..50).contains("http:\\/\\/h:1\\/"), "slashes escaped");
    }

    /// The TorrentDay page: a list of the range's torrents, each with the fields Prowlarr's reader
    /// converts, of the kinds the site sends (numbers, texts), in the site's categories.
    #[test]
    fn torrentday_page_holds_the_fields_prowlarr_reads() {
        let v: serde_json::Value = serde_json::from_str(&json_page_torrentday("s", 0..100)).unwrap();
        let rows = v.as_array().unwrap();
        assert_eq!(rows.len(), 100);
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(r["t"], i as u64 + 1);
            assert!(!r["name"].as_str().unwrap().is_empty());
            assert!([11, 96, 7, 34].contains(&r["c"].as_u64().unwrap()));
            assert!(r["size"].as_u64().unwrap() > 0 && r["files"].as_u64().unwrap() > 0);
            assert!(r["completed"].is_u64() && r["seeders"].is_u64() && r["leechers"].is_u64() && r["ctime"].is_u64());
            assert!(r["imdb-id"].is_string() && r["download-multiplier"].is_number());
        }
        assert_eq!(rows.iter().filter(|r| r["download-multiplier"] == 0).count(), 25);
        assert_eq!(rows.iter().filter(|r| r["imdb-id"] != "").count(), 34, "movies, every third");
    }

    #[test]
    fn tamilmv_topics_are_new_for_every_term_and_hold_it() {
        let tids = |q: &str| -> Vec<u64> {
            let v: serde_json::Value = serde_json::from_str(&tamilmv_search(q, 20)).unwrap();
            assert_eq!(v["total"], 20);
            v["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    assert!(
                        r["title"].as_str().unwrap().starts_with(&format!("{q} ")) && r["starter_role"] == "Uploader"
                    );
                    r["tid"].as_u64().unwrap()
                })
                .collect()
        };
        let (a, b) = (tids("t1q"), tids("t2q"));
        assert!(a.iter().all(|t| *t >= 10_000 && !b.contains(t)), "{a:?} {b:?}");
        let page = tamilmv_topic(&format!("/forums/topic/{}-t1q-movie-0-2026-tamil-true-web-dl/", a[0])).unwrap();
        assert_eq!(page.matches("data-fileext=\"torrent\"").count(), 3);
        assert_eq!(page.matches("www.1TamilMV.bench - t1q movie 0 2026 tamil true web dl - ").count(), 3);
        assert_eq!(page.matches("magnet:?xt=urn:btih:").count(), 3);
        assert!(page.contains("<time datetime=\"2026-") && page.contains("11-tamil-new-movies"));
        assert_eq!(tamilmv_topic("/forums/forum/11-tamil-new-movies/"), None);
    }

    #[test]
    fn ptp_page_groups_torrents_into_films() {
        let v: serde_json::Value = serde_json::from_str(&json_page_ptp("s", 100, 0..100)).unwrap();
        let films = v["Movies"].as_array().unwrap();
        assert_eq!(films.len(), 40);
        let counts: Vec<usize> = films.iter().take(4).map(|f| f["Torrents"].as_array().unwrap().len()).collect();
        assert_eq!(counts, [3, 2, 1, 4]);
        let ids: Vec<u64> = films
            .iter()
            .flat_map(|f| f["Torrents"].as_array().unwrap().iter().map(|t| t["Id"].as_u64().unwrap()))
            .collect();
        assert_eq!(ids, (1..=100).collect::<Vec<_>>());
        assert_eq!(v["TotalResults"], "100");
        let t = &films[0]["Torrents"][0];
        assert!(t["Size"].is_string() && t["Seeders"].is_string() && t["Scene"].is_boolean());
        let v: serde_json::Value = serde_json::from_str(&json_page_ptp("s", 100, 1..4)).unwrap();
        let counts: Vec<usize> =
            v["Movies"].as_array().unwrap().iter().map(|f| f["Torrents"].as_array().unwrap().len()).collect();
        assert_eq!(counts, [2, 1]);
        assert_eq!(
            json_page_ptp("s", 100, 0..0),
            "{\"TotalResults\":\"100\",\"Page\":\"1\",\"Movies\":[],\"AuthKey\":\"mockauthkey\",\"PassKey\":\"mockpasskey\"}"
        );
    }

    #[test]
    fn json_page_is_valid_json() {
        let v: serde_json::Value = serde_json::from_str(&json_page("s", 150, 0..100)).unwrap();
        assert_eq!(v["data"].as_array().unwrap().len(), 100);
        assert_eq!(v["total"], 150);
    }

    #[test]
    fn unit3d_pages_are_well_formed() {
        let v: serde_json::Value =
            serde_json::from_str(&json_page_unit3d("s", "http://h/site/s/", 150, 0..100)).unwrap();
        let rows = v["data"].as_array().unwrap();
        assert_eq!(rows.len(), 100);
        assert_eq!(rows[0]["attributes"]["name"], "Amélie.1.2001.1080p.BluRay.DTS.x264-MÖCK");
        assert_eq!(rows[0]["attributes"]["download_link"], "http://h/site/s/download/1.torrent?rsskey=mockrsskey");
        let html = html_page_unit3d("s", 150, 0..100);
        assert_eq!(html.matches("<tr class=\"torrent-search--list__row").count(), 100);
        assert_eq!(ago(3 * 3600), "3 hours ago");
        assert_eq!(ago(86_400), "1 day ago");
    }

    /// The details page links its own release's file once, under `a.index`, and is about 25 kB.
    #[test]
    fn details_page_links_the_file() {
        let page = details_page("s", 7);
        assert_eq!(page.matches("href=\"download/").count(), 1);
        assert!(page.contains("<a class=\"index\" href=\"download/7.torrent\">"));
        assert!(page.contains(&release("s", 6).infohash));
        assert!((20_000..30_000).contains(&page.len()), "{} bytes", page.len());
    }

    #[test]
    fn torrent_is_well_formed_bencode_shell() {
        let t = torrent_file("s", 1, None);
        assert!(t.starts_with(b"d8:announce"));
        assert!(t.ends_with(b"ee"));
        let pieces_at = t.windows(10).position(|w| w == b"6:pieces80").unwrap();
        assert_eq!(t.len() - (pieces_at + 11), 80 + 2);
    }

    /// A sized torrent has exactly the size asked for, its `length` matches its pieces, and
    /// it stays one well-formed dictionary (keys in order: announce, comment, info).
    #[test]
    fn sized_torrents_are_exact() {
        for size in [400, 1_000, 4_096, 51_200, 51_201, 51_219, 100_000] {
            let t = torrent_file("s", 7, Some(size));
            assert_eq!(t.len(), size, "size {size}");
            assert!(t.starts_with(b"d8:announce") && t.ends_with(b"ee"));
            let text = String::from_utf8_lossy(&t);
            let pieces: usize = text.split("6:pieces").nth(1).unwrap().split(':').next().unwrap().parse().unwrap();
            let length: usize = text.split("6:lengthi").nth(1).unwrap().split('e').next().unwrap().parse().unwrap();
            assert_eq!(pieces % 20, 0);
            assert_eq!(length, pieces / 20 * 262_144);
            let pieces_at = text.find("6:pieces").unwrap() + 8 + pieces.to_string().len() + 1;
            assert_eq!(t.len() - pieces_at, pieces + 2, "size {size}: pieces then the two ends");
            if let Some(c) = text.find("7:comment") {
                assert!(c < text.find("4:info").unwrap());
            }
        }
        assert_eq!(torrent_file("s", 7, Some(51_200)), torrent_file("s", 7, Some(51_200)));
    }
}
