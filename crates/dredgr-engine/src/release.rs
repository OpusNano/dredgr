//! Releases: what a search returns, and how field text becomes typed values.
//!
//! The fields of a row arrive as text ([`crate::search`]); this module turns that text into
//! sizes, counts, dates, factors and ids. The format reference only says "units are handled
//! automatically" and "European numbering schemes are dealt with", so every parser here is this
//! module's reading and marked **Probe** (`docs/VERIFICATION.md` 2.3).

use crate::date::{self, Clock, Timestamp};

/// One result of a search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub title: String,
    /// Absolute URL of the torrent file, if the definition gives one.
    pub download: Option<String>,
    pub magnet: Option<String>,
    pub infohash: Option<String>,
    /// Absolute URL of the details page.
    pub details: Option<String>,
    /// Standard and custom category ids, in the order they are reported.
    pub categories: Vec<u32>,
    pub size: Option<u64>,
    pub files: Option<u64>,
    pub grabs: Option<u64>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub published: Timestamp,
    /// `None` when the definition has no such field: Prowlarr then writes no attribute
    /// (observed 2026-11-11), and the apps read the absence as 1.
    pub download_volume_factor: Option<f64>,
    pub upload_volume_factor: Option<f64>,
    pub minimum_ratio: Option<f64>,
    pub minimum_seed_time: Option<u64>,
    pub imdb: Option<u64>,
    pub tmdb: Option<u64>,
    pub tvdb: Option<u64>,
    pub tvrage: Option<u64>,
    pub tvmaze: Option<u64>,
    pub trakt: Option<u64>,
    pub douban: Option<u64>,
    pub poster: Option<String>,
    pub description: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub author: Option<String>,
    pub book_title: Option<String>,
    pub publisher: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub label: Option<String>,
    pub track: Option<String>,
}

impl Release {
    /// Seeders plus leechers, the Torznab `peers` value. **Probe**: whether Prowlarr adds them.
    pub fn peers(&self) -> Option<u64> {
        match (self.seeders, self.leechers) {
            (None, None) => None,
            (s, l) => Some(s.unwrap_or(0) + l.unwrap_or(0)),
        }
    }
}

/// Read a decimal number the way Prowlarr reads sizes and factors (observed 2026-11-11 with the
/// rig's value probes, `verify/golden/`): spaces are dropped, the last `.` or `,` is the decimal
/// point and every other separator is dropped, so `1.024,5` and `1,024.5` are 1024.5, `1,024` is
/// 1.024 and `1.234.567` is 1234.567. The number is the first run of digits and separators; text
/// around it is ignored. `None` when there is no digit.
pub fn parse_decimal(text: &str) -> Option<f64> {
    let t: String = text.chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}')).collect();
    let start = t.find(|c: char| c.is_ascii_digit())?;
    let negative = t[..start].ends_with('-');
    let run: &str = {
        let rest = &t[start..];
        let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(rest.len());
        rest[..end].trim_end_matches(['.', ','])
    };
    let last_sep = run.rfind(['.', ',']);
    let mut normal = String::with_capacity(run.len());
    for (i, c) in run.char_indices() {
        match c {
            '0'..='9' => normal.push(c),
            _ if Some(i) == last_sep => normal.push('.'),
            _ => {}
        }
    }
    let v: f64 = normal.parse().ok()?;
    Some(if negative { -v } else { v })
}

/// A size such as `1.5 GB`, `700MiB`, `1,024.4 MB` or a plain byte count, in bytes. Units are
/// powers of 1024 whether written `GB`, `Gb` or `GiB`; the result is truncated. Text that is not a
/// size, and the empty text, is 0 (observed: Prowlarr reports size 0, it does not fail).
/// **Probe**: units beyond B, KB to TB and their `iB` forms, and unit words in other languages.
pub fn parse_size(text: &str) -> u64 {
    let Some(value) = parse_decimal(text) else { return 0 };
    let unit_start = text.rfind(|c: char| c.is_ascii_digit()).map_or(text.len(), |i| i + 1);
    let unit: String = text[unit_start..].trim().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    let power = match unit.as_str() {
        "k" | "kb" | "kib" => 1,
        "m" | "mb" | "mib" => 2,
        "g" | "gb" | "gib" => 3,
        "t" | "tb" | "tib" => 4,
        "p" | "pb" | "pib" => 5,
        _ => 0,
    };
    if value <= 0.0 {
        return 0;
    }
    let bytes = value * 1024f64.powi(power);
    if bytes.is_finite() && bytes < 1.8e19 { bytes as u64 } else { 0 }
}

/// A count (seeders, leechers, grabs, files): the digits of the text, everything else dropped, so
/// `1,234` and `1.234` are 1234, `3.0` is 30, `-5` is 5, and text without digits is 0 (all
/// observed in Prowlarr 2.7.0).
pub fn parse_count(text: &str) -> u64 {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return 0;
    }
    digits.parse().unwrap_or(u64::MAX)
}

/// A factor such as `0.5`, `0,5` or `1`; text that is not a number is 0 (observed: `free` and the
/// empty text give a download factor of 0).
pub fn parse_factor(text: &str) -> f64 {
    parse_decimal(text).unwrap_or(0.0)
}

/// The `date` field, read the way Prowlarr reads it (observed 2026-11-11, `verify/golden/`):
///
/// - empty text fails (and with it the search);
/// - all digits are Unix seconds, failing beyond the year 9999 (so milliseconds fail);
/// - `now`; `today`, `yesterday` and `tomorrow` are midnight, local time;
/// - text with `ago` is a time-ago text;
/// - anything else goes through the general reader, where `Z`, `GMT` and `UTC` are ignored (the
///   time is read as local time) while a numeric offset such as `+02:00` is honoured.
///
/// **Probe**: `tomorrow`, and every form not in the probe table.
pub fn parse_date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, date::DateError> {
    let t = text.trim();
    let fail = || date::DateError(format!("DateTime parsing failed for `{text}`"));
    if t.is_empty() {
        return Err(fail());
    }
    if t.bytes().all(|b| b.is_ascii_digit()) {
        const YEAR_10000: i64 = 253_402_300_800;
        return t.parse::<i64>().ok().filter(|&s| s < YEAR_10000).map(Timestamp).ok_or_else(fail);
    }
    let lower = t.to_lowercase();
    let local_now = clock.now.0 + i64::from(clock.zone.offset_at(clock.now.0));
    let midnight = |shift: i64| {
        let local = (local_now.div_euclid(86_400) + shift) * 86_400;
        let first = local - i64::from(clock.zone.offset_at(local));
        Timestamp(local - i64::from(clock.zone.offset_at(first)))
    };
    match lower.as_str() {
        "now" => return Ok(clock.now),
        "today" => return Ok(midnight(0)),
        "yesterday" => return Ok(midnight(-1)),
        "tomorrow" => return Ok(midnight(1)),
        _ => {}
    }
    if lower.contains("ago") {
        return date::timeago(t, clock).map_err(|_| fail());
    }
    date::parse_loose_named_zones_local(t, clock).map_err(|_| fail())
}

/// An id from a value or a link: for IMDb the digits after `tt`, otherwise the first run of
/// digits (`https://www.themoviedb.org/movie/603-the-matrix` is 603). **Probe**: the rule for
/// links that hold several numbers.
pub fn parse_id(text: &str, imdb: bool) -> Option<u64> {
    let t = text.trim();
    let start = if imdb { t.find("tt").map(|i| i + 2).filter(|&i| t[i..].starts_with(|c: char| c.is_ascii_digit())) } else { None };
    let from = match start {
        Some(i) => &t[i..],
        None => &t[t.find(|c: char| c.is_ascii_digit())?..],
    };
    let digits: String = from.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&v| v > 0)
}

/// The BitTorrent info hash of a magnet link: the value of its `xt=urn:btih:` parameter.
pub fn magnet_infohash(magnet: &str) -> Option<String> {
    let query = magnet.strip_prefix("magnet:")?.trim_start_matches('?');
    query.split('&').find_map(|p| {
        let v = p.strip_prefix("xt=")?;
        let h = v.get(..9).filter(|s| s.eq_ignore_ascii_case("urn:btih:")).map(|_| &v[9..])?;
        (!h.is_empty()).then(|| h.to_string())
    })
}

/// Resolve a link from a page against the address it came from (RFC 3986 reference resolution,
/// without dot-segment removal in the base). **Probe**: Prowlarr resolves against the configured
/// site link, not the response's final URL (assumed).
pub fn resolve_url(base: &str, link: &str) -> String {
    let link = link.trim();
    if link.is_empty() {
        return base.to_string();
    }
    if let Some(colon) = link.find(':') {
        let scheme = &link[..colon];
        if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return link.to_string();
        }
    }
    let (scheme, rest) = match base.split_once("://") {
        Some(p) => p,
        None => return link.to_string(),
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if let Some(net) = link.strip_prefix("//") {
        return format!("{scheme}://{net}");
    }
    let path_and_more = &rest[authority_end..];
    let base_path = &path_and_more[..path_and_more.find(['?', '#']).unwrap_or(path_and_more.len())];
    if link.starts_with('/') {
        return format!("{scheme}://{authority}{}", remove_dots(link));
    }
    if link.starts_with('?') {
        return format!("{scheme}://{authority}{base_path}{link}");
    }
    if link.starts_with('#') {
        let without = &path_and_more[..path_and_more.find('#').unwrap_or(path_and_more.len())];
        return format!("{scheme}://{authority}{without}{link}");
    }
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..=i],
        None => "/",
    };
    format!("{scheme}://{authority}{}", remove_dots(&format!("{dir}{link}")))
}

/// Remove `.` and `..` segments from a path (RFC 3986 5.2.4); query and fragment are kept as they
/// are.
fn remove_dots(path_and_query: &str) -> String {
    let split = path_and_query.find(['?', '#']).unwrap_or(path_and_query.len());
    let (path, tail) = path_and_query.split_at(split);
    if !path.contains("/.") {
        return path_and_query.to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let n = segments.len();
    for (i, seg) in segments.iter().enumerate() {
        let last = i == n - 1;
        match *seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    format!("{}{tail}", out.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value here is from Prowlarr 2.7.0's answers to the rig's value probes.
    #[test]
    fn decimals_as_prowlarr_reads_them() {
        assert_eq!(parse_decimal("1,024.5"), Some(1024.5));
        assert_eq!(parse_decimal("1.024,5"), Some(1024.5));
        assert_eq!(parse_decimal("1,5"), Some(1.5));
        assert_eq!(parse_decimal("1,024"), Some(1.024));
        assert_eq!(parse_decimal("1.234.567"), Some(1234.567));
        assert_eq!(parse_decimal("1 234"), Some(1234.0));
        assert_eq!(parse_decimal(""), None);
        assert_eq!(parse_decimal("abc"), None);
    }

    #[test]
    fn sizes_as_prowlarr_reads_them() {
        for (text, bytes) in [
            ("1,5 GB", 1_610_612_736),
            ("1.024,5 MB", 1_074_266_112),
            ("1,024 KB", 1048),
            ("700 MiB", 734_003_200),
            ("1.5 TB", 1_649_267_441_664),
            ("512", 512),
            ("3 GiB", 3_221_225_472),
            ("1 234 MB", 1_293_942_784),
            ("2,5", 2),
            ("1.234.567", 1234),
            ("12.5kb", 12_800),
            ("1.5GB", 1_610_612_736),
            ("100 B", 100),
            ("2 Gb", 2_147_483_648),
            ("nonsense", 0),
            ("", 0),
        ] {
            assert_eq!(parse_size(text), bytes, "{text:?}");
        }
    }

    #[test]
    fn counts_and_factors_as_prowlarr_reads_them() {
        for (text, n) in [("1,234", 1234), ("1.234", 1234), ("12abc", 12), (" 7 ", 7), ("-5", 5), ("3.0", 30), ("1 000", 1000), ("2,5", 25), ("+4", 4), ("0x10", 10), ("", 0), ("abc", 0)] {
            assert_eq!(parse_count(text), n, "{text:?}");
        }
        for (text, f) in [("0,5", 0.5), ("0.25", 0.25), ("2", 2.0), ("free", 0.0), ("", 0.0)] {
            assert_eq!(parse_factor(text), f, "{text:?}");
        }
    }

    #[test]
    fn ids_from_values_and_links() {
        assert_eq!(parse_id("tt0133093", true), Some(133_093));
        assert_eq!(parse_id("https://www.imdb.com/title/tt0133093/", true), Some(133_093));
        assert_eq!(parse_id("133093", true), Some(133_093));
        assert_eq!(parse_id("https://www.themoviedb.org/movie/603-the-matrix", false), Some(603));
        assert_eq!(parse_id("0", false), None);
        assert_eq!(parse_id("", false), None);
    }

    #[test]
    fn magnet_hashes() {
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:0afdaedb&dn=x").as_deref(), Some("0afdaedb"));
        assert_eq!(magnet_infohash("magnet:?dn=x&xt=URN:BTIH:ABC").as_deref(), Some("ABC"));
        assert_eq!(magnet_infohash("magnet:?dn=x"), None);
        assert_eq!(magnet_infohash("http://x/?xt=urn:btih:abc"), None);
    }

    #[test]
    fn urls_resolve_like_a_browser() {
        let base = "http://127.0.0.1:18100/site/benchjson/";
        assert_eq!(resolve_url(base, "api/torrents"), "http://127.0.0.1:18100/site/benchjson/api/torrents");
        assert_eq!(resolve_url(base, "/api"), "http://127.0.0.1:18100/api");
        assert_eq!(resolve_url(base, "https://x.invalid/a"), "https://x.invalid/a");
        assert_eq!(resolve_url(base, "//x.invalid/a"), "http://x.invalid/a");
        assert_eq!(resolve_url(base, "../up?x=1"), "http://127.0.0.1:18100/site/up?x=1");
        assert_eq!(resolve_url("https://h.invalid/a/b.php?q=1", "c.php"), "https://h.invalid/a/c.php");
        assert_eq!(resolve_url("https://h.invalid/a/b.php?q=1", "?p=2"), "https://h.invalid/a/b.php?p=2");
        assert_eq!(resolve_url(base, "magnet:?xt=urn:btih:abc"), "magnet:?xt=urn:btih:abc");
    }

    #[test]
    fn dates_as_prowlarr_reads_them() {
        // The rig ran at +0100 (Europe, winter); Prowlarr read `now` as 2026-11-11 10:52:48 UTC.
        let zone = crate::date::FixedZone(3600);
        let now = Timestamp(1_794_394_368);
        let clock = Clock { now, zone: &zone };
        let read = |t: &str| parse_date(t, &clock).map(|t| t.0).ok();
        assert_eq!(read("2024-11-07 10:00:00"), Some(1_730_970_000));
        assert_eq!(read("11/07/2024 10:00:00"), Some(1_730_970_000));
        assert_eq!(read("Thu, 07 Nov 2024 10:00:00 GMT"), Some(1_730_970_000), "GMT is ignored");
        assert_eq!(read("2024-11-07T10:00:00Z"), Some(1_730_970_000), "Z is ignored");
        assert_eq!(read("2024-11-07T10:00:00+02:00"), Some(1_730_966_400));
        assert_eq!(read("7 Nov 2024"), Some(1_730_934_000));
        // In July the rig's zone was at +0200 (summer time).
        let summer = crate::date::FixedZone(7200);
        let july = Clock { now, zone: &summer };
        assert_eq!(parse_date("07.11.2024 10:00", &july).map(|t| t.0).ok(), Some(1_720_684_800), "month first");
        assert_eq!(read("2024-11-07"), Some(1_730_934_000));
        assert_eq!(read("Nov 7, 2024 10:00 PM"), Some(1_731_013_200));
        assert_eq!(read("1730973600000"), None, "milliseconds are past the year 9999");
        assert_eq!(read("17309736"), Some(17_309_736));
        assert_eq!(read("yesterday"), Some(1_794_265_200), "midnight, local");
        assert_eq!(read("2 hours ago"), Some(now.0 - 7200));
        assert_eq!(read("now"), Some(now.0));
        assert_eq!(read(""), None);
        assert_eq!(read("Mon, 18 Sep 2017 19:17:24 +0000"), Some(1_505_762_244), "what the date filters leave");
    }
}
