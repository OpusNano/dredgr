//! The documents the *arr apps read: the Torznab result feed (Newznab's for a Usenet indexer),
//! the caps document and the error document.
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
use dredgr_engine::json::push_dotnet_double;
use dredgr_engine::newznab::Protocol;
use dredgr_engine::release::{ReleaseRef, Releases, tags};

/// What the server calls itself in feeds and caps (Prowlarr writes `Prowlarr`; the apps do not
/// read it).
pub const SERVER_TITLE: &str = "dredgr";

/// The media type of every document here (Prowlarr's, for feeds, caps and errors alike).
pub const CONTENT_TYPE: &str = "application/rss+xml";

const DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

/// The indexer a feed comes from, as written in each item's `prowlarrindexer` element, and what
/// its releases are.
pub struct FeedIndexer<'a> {
    pub id: u32,
    pub name: &'a str,
    pub privacy: Option<Privacy>,
    /// Torrents are written as Torznab items; nzb files (Generic Newznab) as Newznab items.
    pub protocol: Protocol,
}

/// Text as XML element content: `&`, `<` and `>` escaped (quotes are not, as in Prowlarr's
/// feeds). Characters XML 1.0 cannot hold at all are dropped, so the document stays well formed.
/// What Prowlarr does with such characters is not observed (its XML writer refuses them).
pub fn push_text(out: &mut String, s: &str) {
    push_escaped(out, s, false);
}

/// Text as an attribute value in double quotes: also `"` escaped, and line breaks and tabs as
/// character references so they survive attribute-value normalisation.
pub fn push_attr(out: &mut String, s: &str) {
    push_escaped(out, s, true);
}

/// The escaping of [`push_text`] and [`push_attr`]. Runs of characters that need nothing are
/// copied whole: only ASCII can need escaping, and the only characters a Rust string can hold
/// that XML 1.0 cannot, apart from ASCII controls, are U+FFFE and U+FFFF (bytes EF BF BE/BF).
/// C1 controls (U+0080 to U+009F, bytes C2 80 to C2 9F) are dropped as Prowlarr drops them
/// (observed: a page in ISO-8859-1 or windows-1252 holds them, and Prowlarr's engine
/// still sees them, but its feed does not), and so is DEL (U+007F; observed in FileList
/// `name-controls` from JSON, IPTorrents `title-tab` from HTML).
fn push_escaped(out: &mut String, s: &str, attr: bool) {
    let table = if attr { &ATTR_CLASS } else { &TEXT_CLASS };
    let b = s.as_bytes();
    let mut run = 0;
    let mut i = 0;
    loop {
        loop {
            i = next_candidate(b, i);
            if i < b.len() && table[b[i] as usize] == 0 {
                i += 1;
                continue;
            }
            break;
        }
        if i == b.len() {
            break;
        }
        let c = b[i];
        let replacement = match c {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\n' => "&#xA;",
            b'\r' => "&#xD;",
            b'\t' => "&#x9;",
            0xEF => {
                if b.get(i + 1) == Some(&0xBF) && matches!(b.get(i + 2), Some(0xBE | 0xBF)) {
                    out.push_str(&s[run..i]);
                    i += 3;
                    run = i;
                } else {
                    i += 1;
                }
                continue;
            }
            0xC2 => {
                if matches!(b.get(i + 1), Some(0x80..=0x9F)) {
                    out.push_str(&s[run..i]);
                    i += 2;
                    run = i;
                } else {
                    i += 1;
                }
                continue;
            }
            _ => "",
        };
        out.push_str(&s[run..i]);
        out.push_str(replacement);
        i += 1;
        run = i;
    }
    out.push_str(&s[run..]);
}

/// The first byte at or after `from` that may need escaping: below 0x20, `&`, `<`, `>`, `"`, DEL,
/// EF or C2 (the class tables decide), eight bytes at a time.
#[inline]
fn next_candidate(b: &[u8], from: usize) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    /// Bit 7 set in each byte of `v` below `n` (1 to 0x80). Only the lowest flagged byte is
    /// certain: a borrow out of it may flag the bytes above.
    #[inline]
    fn below(v: u64, n: u8) -> u64 {
        v.wrapping_sub(LO * u64::from(n)) & !v & HI
    }
    let zero = |v: u64| below(v, 1);
    let mut i = from;
    while i + 8 <= b.len() {
        let v = u64::from_le_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        let hit = below(v, 0x20)
            | zero(v ^ (LO * u64::from(b'&')))
            | zero(v ^ (LO * u64::from(b'<')))
            | zero(v ^ (LO * u64::from(b'>')))
            | zero(v ^ (LO * u64::from(b'"')))
            | zero(v ^ (LO * 0x7F))
            | zero(v ^ (LO * 0xEF))
            | zero(v ^ (LO * 0xC2));
        if hit != 0 {
            return i + (hit.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while i < b.len() && !(b[i] < 0x20 || matches!(b[i], b'&' | b'<' | b'>' | b'"' | 0x7F | 0xEF | 0xC2)) {
        i += 1;
    }
    i
}

/// Bytes [`push_escaped`] must look at: 1 for element text, also `"`, LF, CR and tab (2) for
/// attribute values. ASCII controls other than tab, LF and CR are dropped, DEL too; EF may start
/// U+FFFE or U+FFFF, C2 a C1 control.
const fn class(attr: bool) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut c = 0;
    while c < 0x20 {
        t[c] = 1;
        c += 1;
    }
    t[b'\t' as usize] = 0;
    t[b'\n' as usize] = 0;
    t[b'\r' as usize] = 0;
    t[b'&' as usize] = 1;
    t[b'<' as usize] = 1;
    t[b'>' as usize] = 1;
    t[0x7F] = 1;
    t[0xEF] = 1;
    t[0xC2] = 1;
    if attr {
        t[b'"' as usize] = 2;
        t[b'\n' as usize] = 2;
        t[b'\r' as usize] = 2;
        t[b'\t' as usize] = 2;
    }
    t
}

static TEXT_CLASS: [u8; 256] = class(false);
static ATTR_CLASS: [u8; 256] = class(true);

/// `ddd, dd MMM yyyy HH:mm:ss zzz` in the server's zone, e.g. `Fri, 06 Nov 2026 22:20:00 +0100`
/// (Prowlarr's `pubDate`). Prowlarr writes `+0000` for a date that came from `now`; the instant
/// is the same, and the apps read the offset.
pub fn pub_date(t: Timestamp, zone: &dyn Zone) -> String {
    let mut out = String::with_capacity(31);
    push_pub_date(&mut out, t, zone);
    out
}

/// [`pub_date`], written straight into a feed.
fn push_pub_date(out: &mut String, t: Timestamp, zone: &dyn Zone) {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // Years 1 to 9999, .NET's dates: an instant within them whose local time is not (the last
    // hour of 9999 east of UTC) is written in UTC, as Prowlarr writes it (observed `nm-time-max`);
    // "year 10000" is a date no app reads.
    const YEARS: std::ops::RangeInclusive<i64> = -62_135_596_800..=253_402_300_799;
    let offset = match zone.offset_at(t.0) {
        o if YEARS.contains(&t.0) && !YEARS.contains(&(t.0 + i64::from(o))) => 0,
        o => o,
    };
    let local = t.0 + i64::from(offset);
    let days = local.div_euclid(86_400);
    let (y, m, d) = date::civil_from_days(days);
    let s = local.rem_euclid(86_400);
    let o = offset.unsigned_abs();
    out.push_str(DAYS[days.rem_euclid(7) as usize]);
    out.push_str(", ");
    push_2(out, u64::from(d));
    out.push(' ');
    out.push_str(MONTHS[m as usize - 1]);
    out.push(' ');
    if (0..10_000).contains(&y) {
        let y = y as u64;
        push_2(out, y / 100);
        push_2(out, y % 100);
    } else {
        let _ = write!(out, "{y:04}");
    }
    out.push(' ');
    push_2(out, (s / 3600) as u64);
    out.push(':');
    push_2(out, (s % 3600 / 60) as u64);
    out.push(':');
    push_2(out, (s % 60) as u64);
    out.push(' ');
    out.push(if offset < 0 { '-' } else { '+' });
    push_2(out, u64::from(o / 3600));
    push_2(out, u64::from(o % 3600 / 60));
}

/// Two decimal digits (`n` < 100).
fn push_2(out: &mut String, n: u64) {
    out.push((b'0' + (n / 10) as u8) as char);
    out.push((b'0' + (n % 10) as u8) as char);
}

/// An unsigned integer in decimal, without a temporary string: made in a stack buffer, two
/// digits at a time, and copied once.
fn push_u64(out: &mut String, mut n: u64) {
    const PAIRS: &[u8; 200] = b"00010203040506070809101112131415161718192021222324252627282930313233343536373839404142434445464748495051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n >= 100 {
        let k = (n % 100) as usize * 2;
        n /= 100;
        i -= 2;
        buf[i..i + 2].copy_from_slice(&PAIRS[k..k + 2]);
    }
    if n >= 10 {
        let k = n as usize * 2;
        i -= 2;
        buf[i..i + 2].copy_from_slice(&PAIRS[k..k + 2]);
    } else {
        i -= 1;
        buf[i] = b'0' + n as u8;
    }
    out.reserve(buf.len() - i);
    buf[i..].iter().for_each(|&d| out.push(d as char));
}

/// An IMDb id's number as `{n:07}` writes it: seven digits at least, zeros in front.
fn push_imdb(out: &mut String, n: u64) {
    let digits = n.checked_ilog10().map_or(1, |l| l as usize + 1);
    out.push_str(&"0000000"[digits.min(7)..]);
    push_u64(out, n);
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

/// The Torznab feed for a search's releases, in the order given. `link` writes the download
/// link handed to the apps for a release (minted by the server, `crate::links::FeedLinks`) into
/// the empty buffer it is given, **already escaped as XML text**, valid both as element content
/// and inside a double-quoted attribute value; it is copied into the item twice as it is. One
/// buffer serves every item.
///
/// A Usenet indexer's feed is Newznab's, as Prowlarr writes it for Generic Newznab (observed
/// 2026-11-16, `nz*` of `cargo xtask compare newznab`): the Newznab namespace and
/// `newznab:attr`, enclosures of type `application/x-nzb`, and none of the torrent attributes
/// (seeders, peers, info hash, ratio and seed time, volume factors, tags).
pub fn write_feed(
    out: &mut String,
    indexer: &FeedIndexer<'_>,
    releases: &Releases,
    link: &mut dyn FnMut(&ReleaseRef<'_>, &mut String),
    zone: &dyn Zone,
) {
    let usenet = indexer.protocol == Protocol::Usenet;
    out.reserve(256 + releases.len() * 2200);
    out.push_str(DECLARATION);
    out.push_str(if usenet {
        "<rss version=\"1.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\">\n"
    } else {
        "<rss version=\"1.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n"
    });
    out.push_str("  <channel>\n    <atom:link rel=\"self\" type=\"application/rss+xml\" />\n    <title>");
    out.push_str(SERVER_TITLE);
    out.push_str("</title>\n");
    let mut source = String::with_capacity(96 + indexer.name.len());
    source.push_str("      <prowlarrindexer id=\"");
    push_u64(&mut source, u64::from(indexer.id));
    source.push_str("\" type=\"");
    source.push_str(privacy_text(indexer.privacy));
    source.push_str("\">");
    push_text(&mut source, indexer.name);
    source.push_str("</prowlarrindexer>\n");
    let mut l = String::new();
    for r in releases.iter() {
        l.clear();
        link(&r, &mut l);
        if usenet {
            write_item::<true>(out, &source, &r, &l, zone);
        } else {
            write_item::<false>(out, &source, &r, &l, zone);
        }
    }
    out.push_str("  </channel>\n</rss>");
}

// An item's tags as single constants, so each is one copy: `open!("size")` is `      <size>`,
// `close!("size")` is `</size>` and a line break, `attr!("files")` opens that `torznab:attr`'s
// value (`newznab:attr`'s in `write_item::<true>`, chosen when compiled).
macro_rules! open {
    ($name:literal) => {
        concat!("      <", $name, ">")
    };
}
macro_rules! close {
    ($name:literal) => {
        concat!("</", $name, ">\n")
    };
}
macro_rules! attr {
    ($name:literal) => {
        if USENET {
            concat!("      <newznab:attr name=\"", $name, "\" value=\"")
        } else {
            concat!("      <torznab:attr name=\"", $name, "\" value=\"")
        }
    };
}
const ATTR_END: &str = "\" />\n";

/// An element with escaped text.
macro_rules! element {
    ($out:ident, $name:literal, $value:expr) => {{
        $out.push_str(open!($name));
        push_text($out, $value);
        $out.push_str(close!($name));
    }};
}

/// A `torznab:attr` if the value is there: text (escaped), a whole number, or a double.
macro_rules! text_attr {
    ($out:ident, $name:literal, $value:expr) => {
        if let Some(v) = $value {
            $out.push_str(attr!($name));
            push_attr($out, v);
            $out.push_str(ATTR_END);
        }
    };
}
macro_rules! num_attr {
    ($out:ident, $name:literal, $value:expr) => {
        if let Some(n) = $value {
            $out.push_str(attr!($name));
            push_u64($out, n);
            $out.push_str(ATTR_END);
        }
    };
}
/// An infinity is written as XML Schema writes one (`INF`, `-INF`), as Prowlarr's feed does
/// (observed AnimeBytes `down-text-inf`).
macro_rules! double_attr {
    ($out:ident, $name:literal, $value:expr) => {
        if let Some(v) = $value {
            $out.push_str(attr!($name));
            if v.is_infinite() {
                $out.push_str(if v > 0.0 { "INF" } else { "-INF" });
            } else {
                push_dotnet_double(v, $out);
            }
            $out.push_str(ATTR_END);
        }
    };
}

/// A torrent's indexer flags, in Prowlarr's order, as the feed writes them as `tag` attributes
/// (and the aggregate search lists them, `native::search`). A site that states its flags
/// (Generic Torznab) has them in the order of `tags::NAMES` (observed 2026-11-16, `tzitems`:
/// doubleupload, halfleech, internal; freeleech, scene). Otherwise (observed): `internal`
/// for a description that starts with `Internal` (case counts: `Internals` too, `internal` and
/// `x | Internal` not), then from the download factor 0 freeleech and 0.5 halfleech (0.25 and
/// 0.75 none), from the upload factor 0 neutralleech and 2 doubleupload (1.5 and 3 none). A
/// native tracker's own flags (set without `STATED`): `golden`, `approved` first, `scene` last.
#[inline]
pub fn each_tag(r: &ReleaseRef<'_>, mut f: impl FnMut(&'static str)) {
    if r.tags & tags::STATED != 0 {
        for (bit, name) in tags::NAMES {
            if r.tags & bit != 0 {
                f(name);
            }
        }
        return;
    }
    // A native tracker's own flags first (PassThePopcorn's, observed `native/ptp.json`).
    if r.tags & tags::GOLDEN != 0 {
        f("golden");
    }
    if r.tags & tags::APPROVED != 0 {
        f("approved");
    }
    // A native tracker's internal flag (BroadcasTheNet's origin, observed `native/btn.json`
    // `rows`: `internal,freeleech`), or a description that says so.
    if r.tags & tags::INTERNAL != 0 || r.description().is_some_and(|d| d.starts_with("Internal")) {
        f("internal");
    }
    // HDBits' exclusive flag, after `internal` (observed `native/hdbits.json` `rows`).
    if r.tags & tags::EXCLUSIVE != 0 {
        f("exclusive");
    }
    match r.download_volume_factor {
        Some(0.0) => f("freeleech"),
        Some(0.5) => f("halfleech"),
        _ => {}
    }
    match r.upload_volume_factor {
        Some(0.0) => f("neutralleech"),
        Some(2.0) => f("doubleupload"),
        _ => {}
    }
    // A native tracker's scene flag, after the derived tags (observed, PassThePopcorn).
    if r.tags & tags::SCENE != 0 {
        f("scene");
    }
}

/// One item; `source` is the indexer's element and `link` the download link, already escaped.
/// `USENET`: an nzb, written as a Newznab item.
fn write_item<const USENET: bool>(out: &mut String, source: &str, r: &ReleaseRef<'_>, link: &str, zone: &dyn Zone) {
    out.push_str(concat!("    <item>\n", open!("title")));
    push_text(out, r.title());
    match r.description() {
        Some(d) => {
            out.push_str(concat!(close!("title"), open!("description")));
            push_text(out, d);
            out.push_str(close!("description"));
        }
        None => out.push_str(concat!(close!("title"), "      <description />\n")),
    }
    // The guid is the site's own when it gives one (Generic Torznab, observed 2026-11-16),
    // else the site's download link, else the magnet (observed for both); a release with neither
    // has its details page, and one with none of them an empty guid (observed 2026-11-14,
    // `cargo xtask compare`, `dredgrprobenolink`).
    match r.guid().or(r.download()).or(r.magnet()).or(r.details()) {
        Some(guid) => element!(out, "guid", guid),
        None => out.push_str("      <guid />\n"),
    }
    out.push_str(source);
    if let Some(d) = r.details() {
        element!(out, "comments", d);
    }
    out.push_str(open!("pubDate"));
    push_pub_date(out, r.published, zone);
    let size = match r.size {
        Some(size) => {
            out.push_str(concat!(close!("pubDate"), open!("size")));
            let start = out.len();
            // Negative only beyond the 64-bit range, written as Prowlarr writes it.
            if size < 0 {
                out.push('-');
            }
            push_u64(out, size.unsigned_abs());
            let digits = start..out.len();
            out.push_str(concat!(close!("size"), open!("link")));
            Some(digits)
        }
        None => {
            out.push_str(concat!(close!("pubDate"), open!("link")));
            None
        }
    };
    out.push_str(link);
    out.push_str(close!("link"));
    for &c in r.categories() {
        out.push_str(open!("category"));
        push_u64(out, u64::from(c));
        out.push_str(close!("category"));
    }
    out.push_str("      <enclosure url=\"");
    out.push_str(link);
    out.push_str("\" length=\"");
    match size {
        Some(digits) => out.extend_from_within(digits),
        None => out.push('0'),
    }
    out.push_str(if USENET {
        "\" type=\"application/x-nzb\" />\n"
    } else {
        "\" type=\"application/x-bittorrent\" />\n"
    });
    for &c in r.categories() {
        out.push_str(attr!("category"));
        push_u64(out, u64::from(c));
        out.push_str(ATTR_END);
    }
    // Tags, in Prowlarr's order ([`each_tag`]); an nzb has none (Prowlarr's Newznab items carry
    // none).
    if !USENET {
        each_tag(r, |name| {
            out.push_str(attr!("tag"));
            out.push_str(name);
            out.push_str(ATTR_END);
        });
    }
    // Languages the site names, one attribute each (Generic Torznab; observed after the tags).
    for language in r.languages().into_iter().flat_map(|l| l.split('\n')) {
        out.push_str(attr!("language"));
        push_attr(out, language);
        out.push_str(ATTR_END);
    }
    // Subtitle languages, one attribute each (a native tracker's; observed after the languages,
    // `native/avistaz.json`).
    for sub in r.subs().into_iter().flat_map(|l| l.split('\n')) {
        out.push_str(attr!("subs"));
        push_attr(out, sub);
        out.push_str(ATTR_END);
    }
    // Always written, empty when the release has none (observed).
    out.push_str(attr!("genre"));
    push_attr(out, r.genre().unwrap_or(""));
    out.push_str(ATTR_END);
    num_attr!(out, "rageid", r.tvrage);
    num_attr!(out, "tvdbid", r.tvdb);
    if let Some(n) = r.imdb {
        out.push_str(attr!("imdb"));
        push_imdb(out, n);
        out.push_str(ATTR_END);
    }
    num_attr!(out, "tmdbid", r.tmdb);
    num_attr!(out, "traktid", r.trakt);
    num_attr!(out, "tvmazeid", r.tvmaze);
    num_attr!(out, "doubanid", r.douban);
    if !USENET {
        num_attr!(out, "seeders", r.seeders);
    }
    num_attr!(out, "files", r.files);
    num_attr!(out, "grabs", r.grabs);
    if !USENET {
        num_attr!(out, "peers", r.peers());
    }
    num_attr!(out, "year", r.year.map(u64::from));
    text_attr!(out, "author", r.author());
    text_attr!(out, "booktitle", r.book_title());
    text_attr!(out, "artist", r.artist());
    text_attr!(out, "album", r.album());
    text_attr!(out, "label", r.label());
    text_attr!(out, "track", r.track());
    if !USENET {
        text_attr!(out, "infohash", r.infohash());
        double_attr!(out, "minimumratio", r.minimum_ratio);
        num_attr!(out, "minimumseedtime", r.minimum_seed_time);
        double_attr!(out, "downloadvolumefactor", r.download_volume_factor);
        double_attr!(out, "uploadvolumefactor", r.upload_volume_factor);
    }
    // Prowlarr writes the poster as `coverurl`; `publisher` and `magneturl` are not written at
    // all (observed with every field set).
    text_attr!(out, "coverurl", r.poster());
    out.push_str("    </item>\n");
}

/// The search parameters of each mode in the order Prowlarr writes them, whatever order the
/// definition uses (observed with every parameter the corpus uses). Parameters outside these
/// lists follow in the definition's order (not observed: the corpus has none).
pub(crate) const TV_ORDER: &[&str] =
    &["q", "season", "ep", "imdbid", "tvdbid", "rid", "tvmazeid", "traktid", "tmdbid", "doubanid", "genre", "year"];
pub(crate) const MOVIE_ORDER: &[&str] = &["q", "imdbid", "tmdbid", "traktid", "genre", "doubanid", "year"];
pub(crate) const MUSIC_ORDER: &[&str] = &["q", "album", "artist", "label", "track", "year", "genre"];
pub(crate) const BOOK_ORDER: &[&str] = &["q", "title", "author", "publisher", "genre", "year"];

fn mode_params(params: &[String], order: &[&str]) -> String {
    let mut out: Vec<&str> = order.iter().copied().filter(|p| params.iter().any(|x| x == p)).collect();
    for p in params {
        if !order.contains(&p.as_str()) && !out.contains(&p.as_str()) {
            out.push(p);
        }
    }
    out.join(",")
}

fn search_element(out: &mut String, element: &str, params: Option<&Vec<String>>, order: &[&str], raw: bool) {
    // `allowrawsearch` marks every mode, available or not (corpus run); Sonarr reads it.
    let engine = if raw { " searchEngine=\"raw\"" } else { "" };
    match params {
        Some(p) => {
            let _ = writeln!(
                out,
                "    <{element} available=\"yes\" supportedParams=\"{}\"{engine} />",
                mode_params(p, order)
            );
        }
        None => {
            let _ = writeln!(out, "    <{element} available=\"no\" supportedParams=\"q\"{engine} />");
        }
    }
}

/// Sort key for custom category names: lower-cased text, then case, lower case first (observed:
/// `D-a`, `D-A`, `D-ab`, `D-other`, `D-Other`). Prowlarr uses the host's ICU collation, which
/// differs for accents, punctuation, Cyrillic, Thai and Han (declared in
/// `verify/EXPLAINED.toml`).
fn culture_key(name: &str) -> (String, Vec<bool>) {
    (name.to_lowercase(), name.chars().map(char::is_uppercase).collect())
}

/// The caps document of a definition.
pub fn write_caps(out: &mut String, def: &Definition, map: &CategoryMap) {
    write_caps_of(out, (100, 100), &def.caps.modes, def.caps.allow_raw_search, map, &[]);
}

/// The caps document of a Generic Torznab indexer, as Prowlarr writes it from the site's caps
/// (observed, `add-tz*.json` of `cargo xtask compare newznab`): the site's limits (100 and 100
/// without), each available mode with `q` first even where the site does not list it, and the
/// categories as for a definition, every site category also as the custom `100000 + id`.
pub fn write_torznab_caps(out: &mut String, caps: &dredgr_engine::newznab::Caps) {
    let mode = |m: &dredgr_engine::newznab::Mode| {
        m.available().then(|| {
            std::iter::once("q")
                .chain(m.params.iter().copied().filter(|&p| p != "q"))
                .map(str::to_string)
                .collect::<Vec<String>>()
        })
    };
    let modes = Modes {
        search: mode(&caps.search),
        tv_search: mode(&caps.tv),
        movie_search: mode(&caps.movie),
        music_search: mode(&caps.music),
        book_search: mode(&caps.book),
    };
    write_caps_of(out, caps.limits.unwrap_or((100, 100)), &modes, caps.raw_search, &caps.map, &caps.tags);
}

/// A caps document: `limits` as (default, max).
fn write_caps_of(
    out: &mut String,
    limits: (u32, u32),
    modes: &Modes,
    raw: bool,
    map: &CategoryMap,
    tags: &[(&str, &str)],
) {
    out.push_str(DECLARATION);
    out.push_str("<caps>\n");
    let _ = writeln!(out, "  <server title=\"{SERVER_TITLE}\" />");
    let _ = writeln!(out, "  <limits default=\"{}\" max=\"{}\" />", limits.0, limits.1);
    out.push_str("  <searching>\n");
    let Modes { search, tv_search, movie_search, music_search, book_search } = modes;
    search_element(out, "search", search.as_ref(), &["q"], raw);
    search_element(out, "tv-search", tv_search.as_ref(), TV_ORDER, raw);
    search_element(out, "movie-search", movie_search.as_ref(), MOVIE_ORDER, raw);
    search_element(out, "music-search", music_search.as_ref(), MUSIC_ORDER, raw);
    // `audio-search` repeats `music-search` (observed).
    search_element(out, "audio-search", music_search.as_ref(), MUSIC_ORDER, raw);
    search_element(out, "book-search", book_search.as_ref(), BOOK_ORDER, raw);
    out.push_str("  </searching>\n");
    // Without categories the element is empty (observed: a Torznab site whose caps list none).
    if map.mappings.is_empty() {
        out.push_str("  <categories />\n");
        write_tags(out, tags);
        return;
    }
    out.push_str("  <categories>\n");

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
    // Custom categories, sorted by name, equal names in the definition's order; every mapping
    // is listed, also two that land on one id (observed: `7` and `007`, and one tracker id
    // mapped twice with one description in the corpus run).
    let mut custom: Vec<(u32, &str)> =
        map.mappings.iter().filter_map(|m| Some((m.custom?, m.desc.as_deref()?))).collect();
    custom.sort_by_cached_key(|(_, n)| culture_key(n));
    for (id, n) in custom {
        let _ = write!(out, "    <category id=\"{id}\" name=\"");
        push_attr(out, n);
        out.push_str("\" />\n");
    }
    out.push_str("  </categories>\n");
    write_tags(out, tags);
}

/// The caps' `<tags>` and the document's end: each flag the releases may carry, in the
/// indexer's order (observed, PassThePopcorn's `freeleech`, `golden`, `approved`); empty for most.
fn write_tags(out: &mut String, tags: &[(&str, &str)]) {
    if tags.is_empty() {
        out.push_str("  <tags />\n</caps>");
        return;
    }
    out.push_str("  <tags>\n");
    for (name, description) in tags {
        out.push_str("    <tag name=\"");
        push_attr(out, name);
        out.push_str("\" description=\"");
        push_attr(out, description);
        out.push_str("\" />\n");
    }
    out.push_str("  </tags>\n</caps>");
}

/// The caps dredgr answers for indexer id 0, the one the apps' connection test asks for
/// (Prowlarr's, observed, `verify/golden/<prowlarr>/test/id0.json`): every mode with `q`
/// (`tv-search` also `season` and `ep`), and every standard category (2090 Movies/x265 and 5090
/// TV/x265 among them, which no definition maps) and `0 Other` with `10` and `20`.
pub fn write_test_caps(out: &mut String) {
    out.push_str(DECLARATION);
    out.push_str("<caps>\n");
    let _ = writeln!(out, "  <server title=\"{SERVER_TITLE}\" />");
    out.push_str("  <limits default=\"100\" max=\"100\" />\n  <searching>\n");
    for (element, params) in [
        ("search", "q"),
        ("tv-search", "q,season,ep"),
        ("movie-search", "q"),
        ("music-search", "q"),
        ("audio-search", "q"),
        ("book-search", "q"),
    ] {
        let _ = writeln!(out, "    <{element} available=\"yes\" supportedParams=\"{params}\" />");
    }
    out.push_str("  </searching>\n  <categories>\n");
    let mut all: Vec<(u32, &str)> = vec![(0, "Other"), (10, "Other/Misc"), (20, "Other/Hashed")];
    all.extend_from_slice(categories::STANDARD);
    all.sort_unstable_by_key(|&(id, _)| id);
    for &(p, name) in all.iter().filter(|(id, _)| id % 1000 == 0) {
        let _ = write!(out, "    <category id=\"{p}\" name=\"");
        push_attr(out, name);
        out.push_str("\">\n");
        for &(c, name) in all.iter().filter(|&&(c, _)| c != p && c / 1000 * 1000 == p) {
            let _ = write!(out, "      <subcat id=\"{c}\" name=\"");
            push_attr(out, name);
            out.push_str("\" />\n");
        }
        out.push_str("    </category>\n");
    }
    out.push_str("  </categories>\n  <tags />\n</caps>");
}

/// The feed dredgr answers for indexer id 0 to every search (Prowlarr's, observed): one Usenet
/// release, `Test Release`, dated `now`, whose links are Prowlarr's site (never fetched: the
/// apps only check that the feed reads).
pub fn write_test_feed(out: &mut String, now: Timestamp, zone: &dyn Zone) {
    out.push_str(DECLARATION);
    out.push_str("<rss version=\"1.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\">\n");
    out.push_str("  <channel>\n    <atom:link rel=\"self\" type=\"application/rss+xml\" />\n    <title>");
    out.push_str(SERVER_TITLE);
    out.push_str("</title>\n    <item>\n      <title>Test Release</title>\n      <description />\n      <guid>https://prowlarr.com</guid>\n");
    out.push_str("      <prowlarrindexer id=\"0\" type=\"public\" />\n      <pubDate>");
    push_pub_date(out, now, zone);
    out.push_str("</pubDate>\n      <size />\n      <link>https://prowlarr.com</link>\n      <enclosure url=\"https://prowlarr.com\" type=\"application/x-nzb\" />\n");
    out.push_str("      <newznab:attr name=\"genre\" value=\"\" />\n    </item>\n  </channel>\n</rss>");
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
    /// A character-at-a-time escaper that [`push_text`] and [`push_attr`] must equal.
    fn reference(s: &str, attr: bool) -> String {
        // XML 1.0 characters, without DEL and the C1 controls Prowlarr drops.
        let xml_char = |c: char| matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{7E}' | '\u{A0}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}');
        let mut out = String::new();
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' if attr => out.push_str("&quot;"),
                '\n' if attr => out.push_str("&#xA;"),
                '\r' if attr => out.push_str("&#xD;"),
                '\t' if attr => out.push_str("&#x9;"),
                c if xml_char(c) => out.push(c),
                _ => {}
            }
        }
        out
    }

    #[test]
    fn escaping_equals_the_reference() {
        let alphabet = [
            'a',
            '&',
            '<',
            '>',
            '"',
            '\'',
            '\n',
            '\r',
            '\t',
            '\0',
            '\u{1}',
            '\u{1F}',
            ' ',
            '\u{7F}',
            '\u{80}',
            '\u{9F}',
            '\u{A0}',
            '\u{BF}',
            'é',
            '\u{D7FF}',
            '\u{E000}',
            '\u{FFFD}',
            '\u{FFFE}',
            '\u{FFFF}',
            '\u{10000}',
            '😀',
        ];
        let mut cases: Vec<String> = vec![String::new()];
        let mut last: Vec<String> = vec![String::new()];
        for _ in 0..3 {
            last = last.iter().flat_map(|p| alphabet.iter().map(move |c| format!("{p}{c}"))).collect();
            cases.extend(last.iter().cloned());
        }
        cases.push(alphabet.iter().cycle().take(200).collect());
        let pairs: Vec<String> = cases.iter().filter(|c| c.chars().count() == 2).cloned().collect();
        for offset_past_a_word in 0..10 {
            for p in &pairs {
                cases.push(format!("{}{p}{}", "x".repeat(offset_past_a_word), "y".repeat(9)));
            }
        }
        for case in &cases {
            for attr in [false, true] {
                let mut got = String::new();
                if attr {
                    push_attr(&mut got, case)
                } else {
                    push_text(&mut got, case)
                }
                assert_eq!(got, reference(case, attr), "{case:?} attr={attr}");
            }
        }
        assert!(cases.len() > 10_000);
    }

    use super::*;
    use dredgr_engine::date::FixedZone;

    /// Dates past a signed 32-bit `time_t`'s end (2038-01-19 03:14:07 UTC) and a `u32`'s (2106)
    /// read and served alike on every system: `i64` seconds throughout, no libc call.
    #[test]
    fn dates_past_2038_read_and_served() {
        let c = dredgr_engine::date::Clock { now: Timestamp(1_794_000_000), zone: &FixedZone(0) };
        for (text, secs, served) in [
            ("2038-01-19T03:14:08Z", 2_147_483_648, "Tue, 19 Jan 2038 03:14:08 +0000"),
            ("Sun, 07 Feb 2106 06:28:16 GMT", 4_294_967_296, "Sun, 07 Feb 2106 06:28:16 +0000"),
        ] {
            let t = dredgr_engine::date::parse_loose(text, &c).expect(text);
            assert_eq!(t, Timestamp(secs), "{text}");
            assert_eq!(pub_date(t, &FixedZone(0)), served);
        }
    }

    #[test]
    fn dates() {
        let cet = FixedZone(3600);
        assert_eq!(pub_date(Timestamp(1_794_000_000), &cet), "Fri, 06 Nov 2026 22:20:00 +0100");
        assert_eq!(pub_date(Timestamp(0), &FixedZone(-5 * 3600 - 1800)), "Wed, 31 Dec 1969 18:30:00 -0530");
        assert_eq!(short_local(Timestamp(1_794_402_157), &cet), "11/11/2026 14:02:37");
        assert_eq!(pub_date(Timestamp(253_402_300_800), &FixedZone(0)), "Sat, 01 Jan 10000 00:00:00 +0000");
        assert_eq!(pub_date(Timestamp(-62_167_219_201), &FixedZone(0)), "Fri, 31 Dec -001 23:59:59 +0000");
        assert_eq!(pub_date(Timestamp(-62_167_219_200), &cet), "Sat, 01 Jan 0000 01:00:00 +0100");
        assert_eq!(
            pub_date(Timestamp(253_402_300_799), &cet),
            "Fri, 31 Dec 9999 23:59:59 +0000",
            "local time past 9999: in UTC"
        );
        assert_eq!(pub_date(Timestamp(253_402_293_600), &cet), "Fri, 31 Dec 9999 23:00:00 +0100");
        assert_eq!(pub_date(Timestamp(253_402_297_200), &cet), "Fri, 31 Dec 9999 23:00:00 +0000");
        assert_eq!(pub_date(Timestamp(-62_135_596_800), &FixedZone(-3600)), "Mon, 01 Jan 0001 00:00:00 +0000");
        for (i, t) in (-2_000_000_000i64..4_000_000_000).step_by(7_777_777).enumerate() {
            let zone = FixedZone([0, 3600, -16_200, 50_400, -43_200][i % 5]);
            let off = zone.offset_at(t);
            let local = t + i64::from(off);
            let (y, m, d) = date::civil_from_days(local.div_euclid(86_400));
            let s = local.rem_euclid(86_400);
            let day =
                ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][local.div_euclid(86_400).rem_euclid(7) as usize];
            let month =
                ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1];
            let o = off.unsigned_abs();
            let sign = if off < 0 { '-' } else { '+' };
            let want = format!(
                "{day}, {d:02} {month} {y:04} {:02}:{:02}:{:02} {sign}{:02}{:02}",
                s / 3600,
                s % 3600 / 60,
                s % 60,
                o / 3600,
                o % 3600 / 60
            );
            assert_eq!(pub_date(Timestamp(t), &zone), want, "{t}");
        }
    }

    #[test]
    fn numbers() {
        let mut cases: Vec<u64> =
            vec![0, 1, 9, 10, 99, 100, 101, 999, 1000, 5000, 100_002, 1_503_238_553, u64::MAX, u64::MAX - 1];
        cases.extend((0..20).flat_map(|k| [10u64.pow(k), 10u64.pow(k) - 1, 10u64.pow(k) + 1]));
        cases.extend((0..2000).map(|i| i * 7919));
        for n in cases {
            let mut out = String::from("x");
            push_u64(&mut out, n);
            assert_eq!(out[1..], n.to_string());
            let mut out = String::from("x");
            push_imdb(&mut out, n);
            assert_eq!(out[1..], format!("{n:07}"));
        }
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
        let p: Vec<String> =
            ["q", "season", "ep", "imdbid", "tvdbid", "rid", "tvmazeid", "tmdbid", "traktid", "doubanid"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        assert_eq!(mode_params(&p, TV_ORDER), "q,season,ep,imdbid,tvdbid,rid,tvmazeid,traktid,tmdbid,doubanid");
    }

    #[test]
    fn custom_names_in_culture_order() {
        let mut names =
            vec!["D-Other", "D-b", "D-A", "D-a", "Anime", "D-other", "D-ab", "TV & Shows", "D-007", "Movies", "D-1a"];
        names.sort_by_cached_key(|n| culture_key(n));
        assert_eq!(
            names,
            ["Anime", "D-007", "D-1a", "D-a", "D-A", "D-ab", "D-b", "D-other", "D-Other", "Movies", "TV & Shows"]
        );
    }
}
