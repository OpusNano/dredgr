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

/// The releases of one search (D-077): their text in one buffer and their category ids in one
/// list, so a search makes a few allocations for all its releases instead of about five per
/// release, and the thread that writes the feed frees three blocks instead of hundreds that
/// another thread allocated. Read them through [`Releases::iter`]; [`Releases::to_vec`] gives
/// owned [`Release`] values.
#[derive(Clone, Debug, Default)]
pub struct Releases {
    text: String,
    categories: Vec<u32>,
    items: Vec<ReleaseValues>,
}

/// A piece of [`Releases`]' text or category list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    start: u32,
    end: u32,
}

/// A release inside [`Releases`]: its numbers, and where its text is. Read through
/// [`ReleaseRef`], which also gives the text.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReleaseValues {
    pub(crate) title: Span,
    pub(crate) download: Option<Span>,
    pub(crate) magnet: Option<Span>,
    pub(crate) infohash: Option<Span>,
    pub(crate) details: Option<Span>,
    pub(crate) poster: Option<Span>,
    pub(crate) description: Option<Span>,
    pub(crate) genre: Option<Span>,
    pub(crate) author: Option<Span>,
    pub(crate) book_title: Option<Span>,
    pub(crate) publisher: Option<Span>,
    pub(crate) album: Option<Span>,
    pub(crate) artist: Option<Span>,
    pub(crate) label: Option<Span>,
    pub(crate) track: Option<Span>,
    pub(crate) categories: Span,
    pub size: Option<u64>,
    pub files: Option<u64>,
    pub grabs: Option<u64>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub published: Timestamp,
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
    pub year: Option<u32>,
}

/// One release of a [`Releases`]: the numbers through `Deref`, the text through methods named as
/// [`Release`]'s fields.
#[derive(Clone, Copy)]
pub struct ReleaseRef<'a> {
    text: &'a str,
    categories: &'a [u32],
    values: &'a ReleaseValues,
}

impl std::ops::Deref for ReleaseRef<'_> {
    type Target = ReleaseValues;
    fn deref(&self) -> &ReleaseValues {
        self.values
    }
}

macro_rules! text_getters {
    ($($name:ident),*) => {
        $(
            pub fn $name(&self) -> Option<&'a str> {
                self.values.$name.map(|s| self.at(s))
            }
        )*
    };
}

impl<'a> ReleaseRef<'a> {
    fn at(&self, s: Span) -> &'a str {
        &self.text[s.start as usize..s.end as usize]
    }

    pub fn title(&self) -> &'a str {
        self.at(self.values.title)
    }

    text_getters!(download, magnet, infohash, details, poster, description, genre, author, book_title, publisher, album, artist, label, track);

    /// Standard and custom category ids, in the order they are reported.
    pub fn categories(&self) -> &'a [u32] {
        &self.categories[self.values.categories.start as usize..self.values.categories.end as usize]
    }

    /// Seeders plus leechers, the Torznab `peers` value (as [`Release::peers`]).
    pub fn peers(&self) -> Option<u64> {
        match (self.seeders, self.leechers) {
            (None, None) => None,
            (s, l) => Some(s.unwrap_or(0) + l.unwrap_or(0)),
        }
    }

    pub fn to_owned(&self) -> Release {
        let v = self.values;
        let own = |s: Option<&str>| s.map(str::to_string);
        Release {
            title: self.title().to_string(),
            download: own(self.download()),
            magnet: own(self.magnet()),
            infohash: own(self.infohash()),
            details: own(self.details()),
            categories: self.categories().to_vec(),
            size: v.size,
            files: v.files,
            grabs: v.grabs,
            seeders: v.seeders,
            leechers: v.leechers,
            published: v.published,
            download_volume_factor: v.download_volume_factor,
            upload_volume_factor: v.upload_volume_factor,
            minimum_ratio: v.minimum_ratio,
            minimum_seed_time: v.minimum_seed_time,
            imdb: v.imdb,
            tmdb: v.tmdb,
            tvdb: v.tvdb,
            tvrage: v.tvrage,
            tvmaze: v.tvmaze,
            trakt: v.trakt,
            douban: v.douban,
            poster: own(self.poster()),
            description: own(self.description()),
            genre: own(self.genre()),
            year: v.year,
            author: own(self.author()),
            book_title: own(self.book_title()),
            publisher: own(self.publisher()),
            album: own(self.album()),
            artist: own(self.artist()),
            label: own(self.label()),
            track: own(self.track()),
        }
    }
}

/// Equal when the releases read the same, wherever their text lies in the buffer.
impl PartialEq for Releases {
    fn eq(&self, other: &Releases) -> bool {
        self.len() == other.len() && self.to_vec() == other.to_vec()
    }
}

/// Where [`Releases`] stood before a release was started, to take it back.
#[derive(Clone, Copy)]
pub struct Mark {
    text: usize,
    categories: usize,
}

impl Releases {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<ReleaseRef<'_>> {
        self.items.get(i).map(|values| ReleaseRef { text: &self.text, categories: &self.categories, values })
    }

    pub fn first(&self) -> Option<ReleaseRef<'_>> {
        self.get(0)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = ReleaseRef<'_>> + '_ {
        self.items.iter().map(|values| ReleaseRef { text: &self.text, categories: &self.categories, values })
    }

    /// Owned copies, for tests and callers that keep releases apart from the search.
    pub fn to_vec(&self) -> Vec<Release> {
        self.iter().map(|r| r.to_owned()).collect()
    }

    /// Keep the first `n` releases.
    pub fn truncate(&mut self, n: usize) {
        self.items.truncate(n);
    }

    /// Room for `n` more releases, with a guess at their text.
    pub fn reserve(&mut self, n: usize, text_per_release: usize) {
        self.items.reserve(n);
        self.text.reserve(n * text_per_release);
        self.categories.reserve(n);
    }

    /// Add an owned release (tests, and callers that build releases themselves).
    pub fn push(&mut self, r: &Release) {
        let mark = self.mark();
        let opt = |me: &mut Releases, s: &Option<String>| s.as_deref().map(|v| me.push_text(v));
        let mut v = ReleaseValues {
            title: self.push_text(&r.title),
            download: opt(self, &r.download),
            magnet: opt(self, &r.magnet),
            infohash: opt(self, &r.infohash),
            details: opt(self, &r.details),
            poster: opt(self, &r.poster),
            description: opt(self, &r.description),
            genre: opt(self, &r.genre),
            author: opt(self, &r.author),
            book_title: opt(self, &r.book_title),
            publisher: opt(self, &r.publisher),
            album: opt(self, &r.album),
            artist: opt(self, &r.artist),
            label: opt(self, &r.label),
            track: opt(self, &r.track),
            categories: Span::default(),
            size: r.size,
            files: r.files,
            grabs: r.grabs,
            seeders: r.seeders,
            leechers: r.leechers,
            published: r.published,
            download_volume_factor: r.download_volume_factor,
            upload_volume_factor: r.upload_volume_factor,
            minimum_ratio: r.minimum_ratio,
            minimum_seed_time: r.minimum_seed_time,
            imdb: r.imdb,
            tmdb: r.tmdb,
            tvdb: r.tvdb,
            tvrage: r.tvrage,
            tvmaze: r.tvmaze,
            trakt: r.trakt,
            douban: r.douban,
            year: r.year,
        };
        self.categories.extend_from_slice(&r.categories);
        v.categories = self.categories_since(mark);
        self.items.push(v);
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark { text: self.text.len(), categories: self.categories.len() }
    }

    /// Forget what was added since `mark` (a release that is not kept).
    pub(crate) fn rollback(&mut self, mark: Mark) {
        self.text.truncate(mark.text);
        self.categories.truncate(mark.categories);
    }

    pub(crate) fn push_text(&mut self, s: &str) -> Span {
        let start = self.text.len();
        self.text.push_str(s);
        Span { start: start as u32, end: self.text.len() as u32 }
    }

    /// The buffer to write a piece of text into in place; [`Releases::span_from`] then names it.
    pub(crate) fn text_mut(&mut self) -> &mut String {
        &mut self.text
    }

    pub(crate) fn span_from(&self, start: usize) -> Span {
        Span { start: start as u32, end: self.text.len() as u32 }
    }

    /// The category list, to append a release's ids to.
    pub(crate) fn categories_mut(&mut self) -> &mut Vec<u32> {
        &mut self.categories
    }

    pub(crate) fn categories_since(&self, mark: Mark) -> Span {
        Span { start: mark.categories as u32, end: self.categories.len() as u32 }
    }

    pub(crate) fn categories_at(&self, s: Span) -> &[u32] {
        &self.categories[s.start as usize..s.end as usize]
    }

    pub(crate) fn push_values(&mut self, v: ReleaseValues) {
        self.items.push(v);
    }
}

impl ReleaseValues {
    pub(crate) fn new(title: Span) -> ReleaseValues {
        ReleaseValues { title, ..ReleaseValues::default() }
    }
}

/// Read a decimal number the way Prowlarr reads sizes and factors (observed 2026-11-11 with the
/// rig's value probes, `verify/golden/`): spaces are dropped, the last `.` or `,` is the decimal
/// point and every other separator is dropped, so `1.024,5` and `1,024.5` are 1024.5, `1,024` is
/// 1.024 and `1.234.567` is 1234.567. The number is the first run of digits and separators; text
/// around it is ignored. `None` when there is no digit.
pub fn parse_decimal(text: &str) -> Option<f64> {
    // The run is collected on the stack; a longer one (never seen in a field) takes the
    // allocating path, which reads the same way.
    const MAX: usize = 96;
    let is_space = |c: char| matches!(c, ' ' | '\u{a0}' | '\u{202f}');
    let mut chars = text.chars().filter(|&c| !is_space(c));
    let mut before = None;
    let first = loop {
        let c = chars.next()?;
        if c.is_ascii_digit() {
            break c;
        }
        before = Some(c);
    };
    let negative = before == Some('-');
    let mut run = [0u8; MAX];
    run[0] = first as u8;
    let mut len = 1;
    for c in chars {
        if !(c.is_ascii_digit() || c == '.' || c == ',') {
            break;
        }
        if len == MAX {
            return parse_decimal_long(text);
        }
        run[len] = c as u8;
        len += 1;
    }
    while matches!(run[len - 1], b'.' | b',') {
        len -= 1;
    }
    let run = &run[..len];
    let last_sep = run.iter().rposition(|&b| b == b'.' || b == b',');
    let mut normal = [0u8; MAX];
    let mut n = 0;
    for (i, &b) in run.iter().enumerate() {
        if b.is_ascii_digit() {
            normal[n] = b;
            n += 1;
        } else if Some(i) == last_sep {
            normal[n] = b'.';
            n += 1;
        }
    }
    let v: f64 = std::str::from_utf8(&normal[..n]).ok()?.parse().ok()?;
    Some(if negative { -v } else { v })
}

/// [`parse_decimal`] for a number run too long for its stack buffer.
fn parse_decimal_long(text: &str) -> Option<f64> {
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
    let rest = text[unit_start..].trim();
    let unit = &rest[..rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len())];
    // The letters, lower-cased on the stack (a unit longer than three letters is no unit).
    let mut lower = [0u8; 3];
    let power = if unit.len() > 3 {
        0
    } else {
        for (l, b) in lower.iter_mut().zip(unit.bytes()) {
            *l = b.to_ascii_lowercase();
        }
        match &lower[..unit.len()] {
            b"k" | b"kb" | b"kib" => 1,
            b"m" | b"mb" | b"mib" => 2,
            b"g" | b"gb" | b"gib" => 3,
            b"t" | b"tb" | b"tib" => 4,
            b"p" | b"pb" | b"pib" => 5,
            _ => 0,
        }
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
    // Bytes, not chars: no byte of a multi-byte character is an ASCII digit. Too many digits
    // for a u64 read as the largest one.
    let mut v: u64 = 0;
    for b in text.bytes().filter(u8::is_ascii_digit) {
        match v.checked_mul(10).and_then(|x| x.checked_add(u64::from(b - b'0'))) {
            Some(x) => v = x,
            None => return u64::MAX,
        }
    }
    v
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
    // `today`, `yesterday` and `tomorrow` count from the UTC date of now, and the day is read
    // in local wall-clock time: at midnight, or at the time of day that follows the word
    // (`yesterday 10:00`, `today at 23:30`). Observed at 00:23 local time (+0100), while the UTC
    // date was still the day before: `today` was the UTC date at 00:00 +0100 (D-073).
    // ASCII case folding gives what full lower-casing gave: the only non-ASCII characters whose
    // lower case holds an ASCII letter are the Kelvin sign (`k`) and `İ` (`i`), and none of
    // these words holds a `k` or an `i`.
    let utc_today = clock.now.0.div_euclid(86_400);
    for (word, shift) in [("today", 0), ("yesterday", -1), ("tomorrow", 1)] {
        if !t.get(..word.len()).is_some_and(|head| head.eq_ignore_ascii_case(word)) {
            continue;
        }
        let rest = &t[word.len()..];
        let time = if rest.is_empty() {
            Some(0)
        } else if rest.starts_with(char::is_whitespace) {
            let rest = rest.trim_start();
            // **Probe**: other words between the day and the time (`yesterday, 10:00`).
            let rest = match rest.get(..3) {
                Some(at) if at.eq_ignore_ascii_case("at ") => &rest[3..],
                _ => rest,
            };
            date::time_of_day(rest)
        } else {
            None
        };
        if let Some(time) = time {
            return Ok(Timestamp(clock.local_to_utc((utc_today + shift) * 86_400 + time)));
        }
    }
    if t.eq_ignore_ascii_case("now") {
        return Ok(clock.now);
    }
    if t.as_bytes().windows(3).any(|w| w.eq_ignore_ascii_case(b"ago")) {
        return date::timeago(t, clock).map_err(|_| fail());
    }
    // What the date filters leave, read directly; the general reader agrees on it.
    if let Some(ts) = date::parse_rfc1123_utc(t) {
        return Ok(ts);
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
    let digits = &from[..from.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(from.len())];
    digits.parse().ok().filter(|&v| v > 0)
}

/// The BitTorrent info hash of a magnet link: the value of its `xt=urn:btih:` parameter.
pub fn magnet_infohash(magnet: &str) -> Option<String> {
    magnet_infohash_str(magnet).map(str::to_string)
}

/// [`magnet_infohash`] as a piece of the link.
pub fn magnet_infohash_str(magnet: &str) -> Option<&str> {
    let query = magnet.strip_prefix("magnet:")?.trim_start_matches('?');
    query.split('&').find_map(|p| {
        let v = p.strip_prefix("xt=")?;
        let h = v.get(..9).filter(|s| s.eq_ignore_ascii_case("urn:btih:")).map(|_| &v[9..])?;
        (!h.is_empty()).then_some(h)
    })
}

/// Resolve a link from a page against the address it came from (RFC 3986 reference resolution,
/// without dot-segment removal in the base). **Probe**: Prowlarr resolves against the configured
/// site link, not the response's final URL (assumed).
pub fn resolve_url(base: &str, link: &str) -> String {
    UrlBase::new(base).resolve(link)
}

/// A base address taken apart once, for resolving every link of a page against it
/// ([`resolve_url`] for each link would split the same address again).
pub struct UrlBase<'a> {
    base: &'a str,
    /// Scheme, authority, everything after the authority, its path, and the path's directory
    /// (up to its last `/`); `None` for a base without `://`.
    parts: Option<(&'a str, &'a str, &'a str, &'a str, &'a str)>,
}

impl<'a> UrlBase<'a> {
    pub fn new(base: &'a str) -> UrlBase<'a> {
        let parts = base.split_once("://").map(|(scheme, rest)| {
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let path_and_more = &rest[authority_end..];
            let base_path = &path_and_more[..path_and_more.find(['?', '#']).unwrap_or(path_and_more.len())];
            let dir = match base_path.rfind('/') {
                Some(i) => &base_path[..=i],
                None => "/",
            };
            (scheme, &rest[..authority_end], path_and_more, base_path, dir)
        });
        UrlBase { base, parts }
    }

    /// [`resolve_url`] against this base.
    pub fn resolve(&self, link: &str) -> String {
        let mut out = String::with_capacity(self.base.len() + link.len() + 4);
        self.resolve_into(link, &mut out);
        out
    }

    /// [`UrlBase::resolve`], appended to `out`.
    pub fn resolve_into(&self, link: &str, out: &mut String) {
        let link = link.trim();
        if link.is_empty() {
            out.push_str(self.base);
            return;
        }
        if let Some(colon) = link.find(':') {
            let scheme = &link[..colon];
            if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
                out.push_str(link);
                return;
            }
        }
        let Some((scheme, authority, path_and_more, base_path, dir)) = self.parts else {
            out.push_str(link);
            return;
        };
        // `scheme://authority`, then what the reference adds.
        out.push_str(scheme);
        out.push_str("://");
        if let Some(net) = link.strip_prefix("//") {
            out.push_str(net);
            return;
        }
        out.push_str(authority);
        if link.starts_with('/') {
            push_without_dots(out, "", link);
        } else if link.starts_with('?') {
            out.push_str(base_path);
            out.push_str(link);
        } else if link.starts_with('#') {
            out.push_str(&path_and_more[..path_and_more.find('#').unwrap_or(path_and_more.len())]);
            out.push_str(link);
        } else {
            push_without_dots(out, dir, link);
        }
    }
}

/// Whether a path holds `/.` (a dot segment may start there), without a substring searcher.
#[inline]
fn has_slash_dot(s: &str) -> bool {
    s.as_bytes().windows(2).any(|w| w == b"/.")
}

/// Append the path `dir` + `link` (`dir` empty or ending in `/`, without query) with `.` and
/// `..` segments removed (RFC 3986 5.2.4); query and fragment are kept as they are.
fn push_without_dots(out: &mut String, dir: &str, link: &str) {
    let link_path = &link[..link.find(['?', '#']).unwrap_or(link.len())];
    // The joined path has a dot segment only if one of the pieces has, or the link's first
    // segment starts with a dot right after `dir`'s slash.
    if !has_slash_dot(dir) && !has_slash_dot(link_path) && !(dir.ends_with('/') && link_path.starts_with('.')) {
        out.push_str(dir);
        out.push_str(link);
        return;
    }
    let joined = format!("{dir}{link}");
    let split = joined.find(['?', '#']).unwrap_or(joined.len());
    let (path, tail) = joined.split_at(split);
    if !path.contains("/.") {
        out.push_str(&joined);
        return;
    }
    let mut kept: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let n = segments.len();
    for (i, seg) in segments.iter().enumerate() {
        let last = i == n - 1;
        match *seg {
            "." => {
                if last {
                    kept.push("");
                }
            }
            ".." => {
                if kept.len() > 1 {
                    kept.pop();
                }
                if last {
                    kept.push("");
                }
            }
            s => kept.push(s),
        }
    }
    for (i, seg) in kept.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(seg);
    }
    out.push_str(tail);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Releases kept in one buffer read back as the owned releases they were built from, and a
    /// release taken back leaves nothing behind (D-077).
    #[test]
    fn releases_share_a_buffer() {
        let a = Release { title: "A".into(), download: Some("http://x/a".into()), categories: vec![2000, 100_001], size: Some(7), ..Release::default() };
        let b = Release { title: "B".into(), magnet: Some("magnet:?xt=urn:btih:ab".into()), infohash: Some("ab".into()), categories: vec![2000], genre: Some("g".into()), ..Release::default() };
        let mut all = Releases::default();
        all.push(&a);
        let mark = all.mark();
        all.push_text("dropped");
        all.categories_mut().push(9);
        all.rollback(mark);
        all.push(&b);
        assert_eq!(all.to_vec(), [a.clone(), b.clone()]);
        let second = all.get(1).expect("two");
        assert_eq!((second.title(), second.download(), second.infohash(), second.categories(), second.genre()), ("B", None, Some("ab"), &[2000][..], Some("g")));
        assert_eq!(all.first().map(|r| r.peers()), Some(a.peers()));
        let mut one = all.clone();
        one.truncate(1);
        assert_eq!(one.to_vec(), [a]);
    }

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

    /// The direct reading of the date filters' output gives what the general reader gives, for
    /// every year, month, day of the month, weekday (right and wrong) and the edges of the day,
    /// in zones on both sides of UTC.
    #[test]
    fn filter_output_is_read_as_the_general_reader_reads_it() {
        let now = Timestamp(1_794_394_368);
        let zones = [crate::date::FixedZone(0), crate::date::FixedZone(3600), crate::date::FixedZone(-36_000)];
        let mut checked = 0;
        let mut direct = 0;
        for zone in &zones {
            let clock = Clock { now, zone };
            for year in (1..=9999).step_by(7).chain([1, 1600, 1900, 2000, 2024, 2026, 9999]) {
                for month in 1..=12u32 {
                    for day in [1, 13, 28, 29, 30, 31] {
                        for (h, m, sec) in [(0, 0, 0), (23, 59, 59), (12, 30, 7)] {
                            if day > crate::date::days_in_month(year, month) {
                                continue;
                            }
                            let ts = crate::date::days_from_civil(year, month, day) * 86_400 + i64::from(h * 3600 + m * 60 + sec);
                            let right = crate::date::format_rfc1123(Timestamp(ts));
                            for text in [right.clone(), format!("Xyz{}", &right[3..]), format!("{}{}", if right.starts_with("Mon") { "Tue" } else { "Mon" }, &right[3..])] {
                                let general = crate::date::parse_loose_named_zones_local(&text, &clock).ok();
                                if let Some(fast) = crate::date::parse_rfc1123_utc(&text) {
                                    assert_eq!(Some(fast), general, "{text}");
                                    direct += 1;
                                }
                                assert_eq!(parse_date(&text, &clock).ok(), general, "{text}");
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(direct > 50_000 && checked > direct, "{direct} of {checked}");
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

    /// Day words between local midnight and UTC midnight, from Prowlarr's answers at 2026-11-11
    /// 23:23:07 UTC (00:23 on 2026-11-12 at the rig's +0100): the UTC date is the day counted from.
    #[test]
    fn day_words_count_from_the_utc_date() {
        let zone = crate::date::FixedZone(3600);
        let clock = Clock { now: Timestamp(1_794_439_387), zone: &zone };
        let read = |t: &str| parse_date(t, &clock).map(|t| t.0).ok();
        assert_eq!(read("today"), Some(1_794_351_600), "Wed, 11 Nov 2026 00:00:00 +0100");
        assert_eq!(read("yesterday"), Some(1_794_265_200), "Tue, 10 Nov 2026 00:00:00 +0100");
        assert_eq!(read("tomorrow"), Some(1_794_438_000), "Thu, 12 Nov 2026 00:00:00 +0100");
        assert_eq!(read("yesterday 10:00"), Some(1_794_301_200), "Tue, 10 Nov 2026 10:00:00 +0100");
        assert_eq!(read("today at 23:30"), Some(1_794_436_200), "Wed, 11 Nov 2026 23:30:00 +0100");
        assert_eq!(read("Today 23:30"), Some(1_794_436_200));
        assert_eq!(read("todays"), None);
        assert_eq!(read("today 25:00"), None);
    }
}
