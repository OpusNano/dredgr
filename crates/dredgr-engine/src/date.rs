//! Dates: the .NET custom date formats of `dateparse`, the free-text forms of `timeago` and
//! `fuzzytime`, and the one text form the date filters produce.
//!
//! Time is a [`Timestamp`]: whole seconds since the Unix epoch, UTC. The engine never reads the
//! system clock; the caller passes a [`Clock`] holding "now" and the [`Zone`] that dates without
//! an offset are read in, so results are reproducible and testable.
//!
//! `dateparse` follows .NET `DateTime.ParseExact` with the invariant culture and no style flags,
//! which is this module's reading of the format reference (it links the .NET custom format
//! documentation). The rules that matter:
//!
//! - `d`, `M`, `H`, `h`, `m`, `s` read one or two digits; doubled they read exactly two. `yy` is a
//!   two-digit year (00 to 49 is 2000 to 2049, 50 to 99 is 1950 to 1999), `y` one or two digits
//!   read the same way, `yyyy` exactly four digits.
//! - `MMM`/`MMMM` and `ddd`/`dddd` match English names, ignoring case. A parsed day name must agree
//!   with the date.
//! - `tt` is `AM`/`PM`, `t` its first letter. `h` without a designator is AM; an `H` hour that
//!   contradicts a designator is an error.
//! - `zzz` is a sign, one or two hour digits, an optional `:` and two minute digits; `z`/`zz` the
//!   same with optional minutes.
//! - A space in the format matches exactly one space; any other character must match itself.
//!   Text left over at the end is an error.
//! - A date without year, month and day is today; with only some of them, a missing year is the
//!   current year and a missing month or day is 1. "Today" is the local date, also when the text
//!   has an offset (observed 2026-11-14 at 19:18 local, `cargo xtask compare`,
//!   `dredgrprobefilter`: `08:05 +08:00` through `HH:mm zzz` gave the 14th, when it was already
//!   the 15th at +08:00). **Probe**: the local date or the UTC date (they differ only between
//!   local midnight and 01:00 in the rig's zone).
//! - Without an offset the time is local time in the [`Clock`]'s zone.
//!
//! **Probe**: whether Prowlarr parses with `ParseExact`, the invariant culture and no style flags;
//! the two-digit year window; what "local" is for Prowlarr (the host's zone is assumed). The
//! free-text parsers are this module's own design, built from the format reference's examples,
//! and everything about them is **Probe** (to be settled against Prowlarr with the probe
//! definitions in `rig/defs/`).

use std::fmt;

/// Seconds since 1970-01-01T00:00:00Z.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

/// A time zone: the offset from UTC, in seconds east, at a given instant.
pub trait Zone: Sync {
    fn offset_at(&self, utc: i64) -> i32;
}

/// A zone with one fixed offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedZone(pub i32);

impl Zone for FixedZone {
    fn offset_at(&self, _utc: i64) -> i32 {
        self.0
    }
}

pub const UTC: FixedZone = FixedZone(0);

/// A zone on the EU's summer-time rule (since 1996): `standard` seconds east of UTC, an hour more
/// from the last Sunday of March to the last Sunday of October, both at 01:00 UTC. Madrid is
/// `EuZone(3600)`, Bucharest `EuZone(7200)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EuZone(pub i32);

impl Zone for EuZone {
    fn offset_at(&self, utc: i64) -> i32 {
        let (year, _, _) = civil_from_days(utc.div_euclid(86_400));
        let last_sunday = |month: u32, days: u32| {
            let last = days_from_civil(year, month, days);
            last - (last + 4).rem_euclid(7)
        };
        let summer = last_sunday(3, 31) * 86_400 + 3600..last_sunday(10, 31) * 86_400 + 3600;
        if summer.contains(&utc) { self.0 + 3600 } else { self.0 }
    }
}

/// "Now" and the local zone, supplied by the caller.
#[derive(Clone, Copy)]
pub struct Clock<'a> {
    pub now: Timestamp,
    pub zone: &'a dyn Zone,
}

impl fmt::Debug for Clock<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Clock({}, offset {})", self.now.0, self.zone.offset_at(self.now.0))
    }
}

impl Clock<'_> {
    /// Local wall-clock seconds now.
    fn local_now(&self) -> i64 {
        self.now.0 + i64::from(self.zone.offset_at(self.now.0))
    }

    /// The instant at which local wall-clock time reads `local`. In a gap or overlap of the zone
    /// this settles on one of the candidates, as any wall-clock reading must.
    pub(crate) fn local_to_utc(&self, local: i64) -> i64 {
        let first = local - i64::from(self.zone.offset_at(local));
        local - i64::from(self.zone.offset_at(first))
    }
}

/// Why a date could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateError(pub String);

impl fmt::Display for DateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DateError {}

fn fail<T>(message: impl Into<String>) -> Result<T, DateError> {
    Err(DateError(message.into()))
}

// ----- calendar arithmetic (proleptic Gregorian) -----

/// Days since 1970-01-01 for a civil date.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day number from [`days_from_civil`].
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub(crate) fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 is Sunday.
fn weekday(days: i64) -> u32 {
    (days + 4).rem_euclid(7) as u32
}

/// Wall-clock fields; seconds conversions treat them as if in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Civil {
    pub(crate) year: i64,
    pub(crate) month: u32,
    pub(crate) day: u32,
    pub(crate) hour: u32,
    pub(crate) minute: u32,
    pub(crate) second: u32,
}

impl Civil {
    pub(crate) fn from_secs(secs: i64) -> Civil {
        let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
        let tod = secs.rem_euclid(86_400) as u32;
        Civil { year, month, day, hour: tod / 3600, minute: tod / 60 % 60, second: tod % 60 }
    }

    fn to_secs(self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * 86_400 + i64::from(self.hour * 3600 + self.minute * 60 + self.second)
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// The text Prowlarr gives a date it has read wherever a template or a later filter sees it: the
/// output of the date filters and `.Result.date` (observed). It is .NET's
/// `ddd, dd MMM yyyy HH:mm:ss z`: local wall-clock time and the zone's offset in signed whole
/// hours, e.g. `Thu, 07 Nov 2024 09:00:00 +1`. Read back, the offset is ignored (as Prowlarr's
/// date reader ignores every zone), which gives the same instant.
pub fn format_local(t: Timestamp, zone: &dyn Zone) -> String {
    let mut out = String::with_capacity(28);
    push_local(t, zone, &mut out);
    out
}

/// [`format_local`] appended to a buffer, written digit by digit (no formatter, no allocation
/// once the buffer has room): every row of a search with a date filter does this.
pub fn push_local(t: Timestamp, zone: &dyn Zone, out: &mut String) {
    let offset = zone.offset_at(t.0);
    push_wall(t.0 + i64::from(offset), offset, out);
}

/// The same form for an instant Prowlarr keeps in UTC (`now`): UTC wall-clock time and `+0`
/// (observed: `.Result.date` of `now` read `Sat, 14 Nov 2026 07:25:10 +0` at 08:25 local).
pub fn push_utc(t: Timestamp, out: &mut String) {
    push_wall(t.0, 0, out);
}

fn push_wall(wall: i64, offset: i32, out: &mut String) {
    let c = Civil::from_secs(wall);
    if !(0..10_000).contains(&c.year) {
        return push_wall_wide(c, wall, offset, out);
    }
    // Written into a fixed buffer and appended once: a push per character cost a capacity check
    // each, and 2.9 KB of code on every dated row's path.
    let mut b = *b"Thu, 01 Jan 1970 00:00:00 +00";
    let two = |b: &mut [u8; 29], at: usize, v: u32| {
        b[at] = b'0' + (v / 10 % 10) as u8;
        b[at + 1] = b'0' + (v % 10) as u8;
    };
    b[..3].copy_from_slice(&DAYS[weekday(wall.div_euclid(86_400)) as usize].as_bytes()[..3]);
    two(&mut b, 5, c.day);
    b[8..11].copy_from_slice(&MONTHS[c.month as usize - 1].as_bytes()[..3]);
    let y = c.year as u32;
    two(&mut b, 12, y / 100);
    two(&mut b, 14, y % 100);
    two(&mut b, 17, c.hour);
    two(&mut b, 20, c.minute);
    two(&mut b, 23, c.second);
    if offset < 0 {
        b[26] = b'-';
    }
    let h = offset.unsigned_abs() / 3600;
    let len = if h >= 10 {
        b[27] = b'0' + (h / 10) as u8;
        b[28] = b'0' + (h % 10) as u8;
        29
    } else {
        b[27] = b'0' + h as u8;
        28
    };
    // Only ASCII was written.
    out.push_str(std::str::from_utf8(&b[..len]).unwrap_or_default());
}

/// [`push_wall`] for a year outside four digits, as `{:04}` writes it.
#[cold]
#[inline(never)]
fn push_wall_wide(c: Civil, wall: i64, offset: i32, out: &mut String) {
    use std::fmt::Write as _;
    let wd = weekday(wall.div_euclid(86_400)) as usize;
    let sign = if offset < 0 { '-' } else { '+' };
    let _ = write!(
        out,
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} {sign}{}",
        &DAYS[wd][..3],
        c.day,
        &MONTHS[c.month as usize - 1][..3],
        c.year,
        c.hour,
        c.minute,
        c.second,
        offset.unsigned_abs() / 3600
    );
}

/// The instant of a text exactly as [`format_local`] writes it (names as it capitalises them, a
/// weekday that fits the date, an offset of one or two digits up to 14, which is ignored), read
/// as local time without the general reader: the search flow reads every date filter's output
/// back, and this is that output's shape. `None` for any other text, which then goes through
/// the general reader; that reader gives the same instant for every text this accepts (checked
/// over generated dates in the tests).
pub fn parse_local_form(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    let b = text.as_bytes();
    if !(27..=28).contains(&b.len()) || &b[3..5] != b", " || b[7] != b' ' || b[11] != b' ' || b[16] != b' ' || b[19] != b':' || b[22] != b':' || b[25] != b' ' || !matches!(b[26], b'+' | b'-') {
        return None;
    }
    // Inlined: every row of a search with a date filter reads one of these (out of line, the
    // closure cost about 60 instructions a date).
    #[inline(always)]
    fn num(t: &[u8]) -> Option<u32> {
        t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
    }
    if num(&b[27..])? > 14 {
        return None;
    }
    let (day, year) = (num(&b[5..7])?, num(&b[12..16])?);
    let (hour, minute, second) = (num(&b[17..19])?, num(&b[20..22])?, num(&b[23..25])?);
    let month = match &b[8..11] {
        b"Jan" => 1,
        b"Feb" => 2,
        b"Mar" => 3,
        b"Apr" => 4,
        b"May" => 5,
        b"Jun" => 6,
        b"Jul" => 7,
        b"Aug" => 8,
        b"Sep" => 9,
        b"Oct" => 10,
        b"Nov" => 11,
        b"Dec" => 12,
        _ => return None,
    };
    if year == 0 || day == 0 || day > days_in_month(i64::from(year), month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(i64::from(year), month, day);
    if DAYS[weekday(days) as usize].as_bytes()[..3] != b[..3] {
        return None;
    }
    Some(Timestamp(clock.local_to_utc(days * 86_400 + i64::from(hour * 3600 + minute * 60 + second))))
}

// ----- .NET custom date formats -----

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    /// A character that must appear as written.
    Lit(char),
    /// A space in the format.
    Space,
    Day { len: u8 },
    DayName { full: bool },
    Month { len: u8 },
    MonthName { full: bool },
    Year { len: u8 },
    Hour12 { len: u8 },
    Hour24 { len: u8 },
    Minute { len: u8 },
    Second { len: u8 },
    /// `f` (exact digit count) or `F` (up to that many digits).
    Fraction { len: u8, optional: bool },
    AmPm { len: u8 },
    Offset { len: u8 },
}

/// A compiled .NET custom date format, for parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateFormat {
    source: String,
    items: Vec<Item>,
}

impl DateFormat {
    /// Compile a .NET custom format string. Specifiers the corpus does not use and that need
    /// culture data beyond English names (`g`, `K`) are compile errors.
    pub fn new(format: &str) -> Result<DateFormat, DateError> {
        let chars: Vec<char> = format.chars().collect();
        if chars.is_empty() {
            return fail("empty date format");
        }
        let mut items = Vec::new();
        let mut i = 0;
        // A `%` before a single specifier makes it stand alone (`%d`).
        let mut single = false;
        while i < chars.len() {
            let c = chars[i];
            let mut run = 1;
            if !single {
                while i + run < chars.len() && chars[i + run] == c {
                    run += 1;
                }
            }
            single = false;
            let len = u8::try_from(run).unwrap_or(u8::MAX);
            let item = match c {
                'd' => match run {
                    1 | 2 => Item::Day { len },
                    3 => Item::DayName { full: false },
                    _ => Item::DayName { full: true },
                },
                'M' => match run {
                    1 | 2 => Item::Month { len },
                    3 => Item::MonthName { full: false },
                    _ => Item::MonthName { full: true },
                },
                'y' => Item::Year { len },
                'h' => Item::Hour12 { len: len.min(2) },
                'H' => Item::Hour24 { len: len.min(2) },
                'm' => Item::Minute { len: len.min(2) },
                's' => Item::Second { len: len.min(2) },
                'f' | 'F' if run > 7 => return fail(format!("`{format}`: more than seven `{c}`")),
                'f' => Item::Fraction { len, optional: false },
                'F' => Item::Fraction { len, optional: true },
                't' => Item::AmPm { len: len.min(2) },
                'z' => Item::Offset { len: len.min(3) },
                'g' | 'K' => return fail(format!("`{format}`: the `{c}` specifier is not supported")),
                '%' => {
                    match chars.get(i + 1) {
                        Some(n) if "dMyhHmsfFtz".contains(*n) => single = true,
                        _ => return fail(format!("`{format}`: `%` must be followed by one specifier")),
                    }
                    i += 1;
                    continue;
                }
                '\'' | '"' => {
                    let mut j = i + 1;
                    loop {
                        match chars.get(j) {
                            None => return fail(format!("`{format}`: unterminated quote")),
                            Some(&q) if q == c => break,
                            Some('\\') => {
                                let Some(&e) = chars.get(j + 1) else { return fail(format!("`{format}`: `\\` at the end")) };
                                items.push(Item::Lit(e));
                                j += 2;
                            }
                            Some(&other) => {
                                items.push(if other == ' ' { Item::Space } else { Item::Lit(other) });
                                j += 1;
                            }
                        }
                    }
                    i = j + 1;
                    continue;
                }
                '\\' => {
                    let Some(&e) = chars.get(i + 1) else { return fail(format!("`{format}`: `\\` at the end")) };
                    items.push(Item::Lit(e));
                    i += 2;
                    continue;
                }
                ' ' => {
                    for _ in 0..run {
                        items.push(Item::Space);
                    }
                    i += run;
                    continue;
                }
                // `:` and `/` are the invariant culture's separators, so they stand for themselves.
                other => {
                    for _ in 0..run {
                        items.push(Item::Lit(other));
                    }
                    i += run;
                    continue;
                }
            };
            items.push(item);
            i += run;
        }
        Ok(DateFormat { source: format.to_string(), items })
    }

    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Parse `input` exactly, like .NET `DateTime.ParseExact`.
    pub fn parse(&self, input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
        with_chars(input.chars(), |chars| self.parse_chars(chars, input, clock))
    }

    fn parse_chars(&self, chars: &[char], input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
        let bad = || DateError(format!("`{input}` does not match the date format `{}`", self.source));
        let mut cur = Cursor { chars, pos: 0 };
        let mut f = Fields::default();
        for item in &self.items {
            let ok = match *item {
                Item::Lit(c) => cur.eat(c),
                Item::Space => cur.eat(' '),
                Item::Day { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Day, v)),
                Item::Month { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Month, v)),
                Item::Hour12 { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Hour, v) && f.set(Slot::Hour12, 1)),
                Item::Hour24 { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Hour, v)),
                Item::Minute { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Minute, v)),
                Item::Second { len } => cur.digits_for(len).is_some_and(|v| f.set(Slot::Second, v)),
                Item::Year { len } => {
                    let read = if len <= 2 { cur.digits_for(len).map(two_digit_year) } else { cur.digits(len as usize, len as usize) };
                    read.is_some_and(|v| f.set(Slot::Year, v))
                }
                Item::DayName { full } => cur.name(&DAYS, full).is_some_and(|v| f.set(Slot::Weekday, v)),
                Item::MonthName { full } => cur.name(&MONTHS, full).is_some_and(|v| f.set(Slot::Month, v + 1)),
                Item::Fraction { len, optional } => {
                    let min = if optional { 0 } else { len as usize };
                    cur.digits(min, len as usize).is_some()
                }
                Item::AmPm { len } => cur.am_pm(len).is_some_and(|pm| f.set(Slot::Pm, i64::from(pm))),
                Item::Offset { len } => cur.offset(len).is_some_and(|o| f.set(Slot::Offset, o)),
            };
            if !ok {
                return Err(bad());
            }
        }
        if cur.pos != cur.chars.len() {
            return Err(bad());
        }
        f.resolve(clock).ok_or_else(bad)
    }

    /// Render `t` in this format, in UTC. Only used to test parsing against every format in the
    /// corpus; offsets are written as `+00:00`.
    #[doc(hidden)]
    pub fn format_utc(&self, t: Timestamp) -> String {
        let c = Civil::from_secs(t.0);
        let wd = weekday(t.0.div_euclid(86_400)) as usize;
        let mut out = String::new();
        let num = |out: &mut String, v: i64, len: u8| {
            if len >= 2 {
                out.push_str(&format!("{v:0width$}", width = len as usize));
            } else {
                out.push_str(&v.to_string());
            }
        };
        for item in &self.items {
            match *item {
                Item::Lit(ch) => out.push(ch),
                Item::Space => out.push(' '),
                Item::Day { len } => num(&mut out, i64::from(c.day), len),
                Item::DayName { full } => out.push_str(if full { DAYS[wd] } else { &DAYS[wd][..3] }),
                Item::Month { len } => num(&mut out, i64::from(c.month), len),
                Item::MonthName { full } => {
                    let name = MONTHS[c.month as usize - 1];
                    out.push_str(if full { name } else { &name[..3] });
                }
                Item::Year { len } if len <= 2 => num(&mut out, c.year % 100, len),
                Item::Year { len } => num(&mut out, c.year, len),
                Item::Hour12 { len } => num(&mut out, i64::from((c.hour + 11) % 12 + 1), len),
                Item::Hour24 { len } => num(&mut out, i64::from(c.hour), len),
                Item::Minute { len } => num(&mut out, i64::from(c.minute), len),
                Item::Second { len } => num(&mut out, i64::from(c.second), len),
                Item::Fraction { len, .. } => out.push_str(&"0".repeat(len as usize)),
                Item::AmPm { len } => {
                    let s = if c.hour < 12 { "AM" } else { "PM" };
                    out.push_str(if len == 1 { &s[..1] } else { s });
                }
                Item::Offset { len: 3 } => out.push_str("+00:00"),
                Item::Offset { .. } => out.push_str("+00"),
            }
        }
        out
    }
}

/// .NET's two-digit year window for the invariant culture: 00 to 49 is 2000 to 2049.
fn two_digit_year(v: i64) -> i64 {
    if v >= 100 {
        v
    } else if v <= 49 {
        2000 + v
    } else {
        1900 + v
    }
}

/// Run `f` on the characters `chars` yields, held on the stack when there are few (dates are
/// short), on the heap otherwise.
fn with_chars<R>(mut chars: impl Iterator<Item = char>, f: impl FnOnce(&[char]) -> R) -> R {
    const N: usize = 64;
    let mut buf = ['\0'; N];
    let mut n = 0;
    while let Some(c) = chars.next() {
        if n == N {
            let mut all = buf.to_vec();
            all.push(c);
            all.extend(chars);
            return f(&all);
        }
        buf[n] = c;
        n += 1;
    }
    f(&buf[..n])
}

struct Cursor<'a> {
    chars: &'a [char],
    pos: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Between `min` and `max` ASCII digits, greedily.
    fn digits(&mut self, min: usize, max: usize) -> Option<i64> {
        let mut v: i64 = 0;
        let mut n = 0;
        while n < max {
            match self.peek().and_then(|c| c.to_digit(10).filter(|_| c.is_ascii_digit())) {
                Some(d) => {
                    v = v * 10 + i64::from(d);
                    self.pos += 1;
                    n += 1;
                }
                None => break,
            }
        }
        if n < min {
            self.pos -= n;
            return None;
        }
        Some(v)
    }

    /// One specifier letter reads one or two digits; two letters read exactly two.
    fn digits_for(&mut self, len: u8) -> Option<i64> {
        if len <= 1 { self.digits(1, 2) } else { self.digits(2, 2) }
    }

    /// The longest of `names` (full or first three letters) at the cursor, ignoring case.
    fn name(&mut self, names: &[&str], full: bool) -> Option<i64> {
        let mut best: Option<(usize, usize)> = None;
        for (i, name) in names.iter().enumerate() {
            let name = if full { name } else { &name[..3] };
            if self.starts_with_ignore_case(name) && best.is_none_or(|(_, l)| name.len() > l) {
                best = Some((i, name.len()));
            }
        }
        let (i, len) = best?;
        self.pos += len;
        Some(i as i64)
    }

    fn starts_with_ignore_case(&self, s: &str) -> bool {
        let n = s.chars().count();
        self.chars.len() - self.pos >= n && self.chars[self.pos..self.pos + n].iter().zip(s.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b))
    }

    fn am_pm(&mut self, len: u8) -> Option<bool> {
        for (text, pm) in [("AM", false), ("PM", true)] {
            let text = if len == 1 { &text[..1] } else { text };
            if self.starts_with_ignore_case(text) {
                self.pos += text.len();
                return Some(pm);
            }
        }
        None
    }

    /// An offset from UTC in seconds.
    fn offset(&mut self, len: u8) -> Option<i64> {
        let start = self.pos;
        let sign = match self.peek()? {
            '+' => 1,
            '-' => -1,
            _ => return None,
        };
        self.pos += 1;
        let hours = if len == 2 { self.digits(2, 2) } else { self.digits(1, 2) };
        let Some(hours) = hours else {
            self.pos = start;
            return None;
        };
        // Minutes follow an optional `:`; `zzz` requires them, `z` and `zz` do not.
        let minutes = if self.eat(':') || len == 3 { self.digits(2, 2) } else { Some(self.digits(2, 2).unwrap_or(0)) };
        let Some(minutes) = minutes.filter(|&m| m < 60 && hours <= 14) else {
            self.pos = start;
            return None;
        };
        Some(sign * (hours * 3600 + minutes * 60))
    }
}

#[derive(Clone, Copy)]
enum Slot {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Weekday,
    Pm,
    Hour12,
    Offset,
}

/// Parsed fields; a field given twice must agree with itself (the .NET rule).
#[derive(Default)]
struct Fields {
    values: [Option<i64>; 10],
}

impl Fields {
    fn set(&mut self, slot: Slot, v: i64) -> bool {
        let cell = &mut self.values[slot as usize];
        match *cell {
            Some(old) => old == v,
            None => {
                *cell = Some(v);
                true
            }
        }
    }

    fn get(&self, slot: Slot) -> Option<i64> {
        self.values[slot as usize]
    }

    fn resolve(&self, clock: &Clock<'_>) -> Option<Timestamp> {
        let offset = self.get(Slot::Offset);
        // "Today" is the local date, whatever the offset (see the module notes).
        let today = Civil::from_secs(clock.local_now());
        let (year, month, day) = match (self.get(Slot::Year), self.get(Slot::Month), self.get(Slot::Day)) {
            (None, None, None) => (today.year, i64::from(today.month), i64::from(today.day)),
            (y, None, None) => (y?, 1, 1),
            (y, m, d) => (y.unwrap_or(today.year), m.unwrap_or(1), d.unwrap_or(1)),
        };
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        let month = month as u32;
        if day < 1 || day > i64::from(days_in_month(year, month)) {
            return None;
        }
        let mut hour = self.get(Slot::Hour).unwrap_or(0);
        let pm = self.get(Slot::Pm);
        if self.get(Slot::Hour12).is_some() {
            if hour > 12 {
                return None;
            }
            hour = match (pm == Some(1), hour == 12) {
                (false, true) => 0,
                (false, false) | (true, true) => hour,
                (true, false) => hour + 12,
            };
        } else if (pm == Some(0) && hour >= 12) || (pm == Some(1) && hour < 12) {
            return None;
        }
        let minute = self.get(Slot::Minute).unwrap_or(0);
        let second = self.get(Slot::Second).unwrap_or(0);
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let civil = Civil { year, month, day: day as u32, hour: hour as u32, minute: minute as u32, second: second as u32 };
        let days = days_from_civil(year, month, day as u32);
        if let Some(wd) = self.get(Slot::Weekday)
            && i64::from(weekday(days)) != wd
        {
            return None;
        }
        let local = civil.to_secs();
        Some(Timestamp(match offset {
            Some(o) => local - o,
            None => clock.local_to_utc(local),
        }))
    }
}

// ----- free text: timeago -----

/// A time-ago text as Prowlarr reads it, for the `timeago` filter, the date field's texts with
/// `ago` and IPTorrents (observed, `cargo xt compare`, `dredgrprobefilter` rows 34 to 52;
/// the same reader as IPTorrents' `ago-*`, `sub-*`): lowercased; any text holding `now`,
/// or without an amount, is now (`Just now`, `yesterday`, `sometime`, `an hour ago`); `,`, `ago`
/// and `and` dropped (`1,5 hours` is 15); then each amount (digits and points) and the unit
/// after it, spaces between them allowed, words before and between them skipped (`Uploaded 3
/// days ago`): a unit holding `sec` is seconds (`2 parsecs` too), `min` minutes, `hour` or `hr`
/// hours, `day` days, `week` or `wk` weeks, `month` (or `mo`) 30 days, `year` or `yr` 365 days;
/// `s`, `m`, `h`, `d`, `w`, `y` alone; fractions everywhere (`1.5 months` is 45 days). A unit it
/// does not know fails. The amounts are taken from the local wall-clock time (`8 weeks ago`
/// across the end of summer time keeps the time of day).
pub fn timeago(input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
    let lower = input.to_lowercase();
    if lower.contains("now") {
        return Ok(clock.now);
    }
    let lower = lower.replace(',', "").replace("ago", "").replace("and", "");
    let mut secs = 0.0f64;
    let mut rest = lower.as_str();
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit() || c == '.') {
        let after = &rest[start..];
        let end = after.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(after.len());
        let (number, tail) = after.split_at(end);
        let tail = tail.trim_start();
        let unit_len = tail.find(|c: char| c.is_ascii_digit() || c == '.' || c.is_whitespace()).unwrap_or(tail.len());
        if unit_len == 0 {
            // An amount without a unit ends the text.
            break;
        }
        let unit = &tail[..unit_len];
        let amount: f64 = number.parse().map_err(|_| DateError(format!("`{input}`: `{number}` is not an amount")))?;
        let size = if unit.contains("sec") || unit == "s" {
            1.0
        } else if unit.contains("min") || unit == "m" {
            60.0
        } else if unit.contains("hour") || unit.contains("hr") || unit == "h" {
            3600.0
        } else if unit.contains("day") || unit == "d" {
            86_400.0
        } else if unit.contains("week") || unit.contains("wk") || unit == "w" {
            604_800.0
        } else if unit.contains("month") || unit == "mo" {
            2_592_000.0
        } else if unit.contains("year") || unit.contains("yr") || unit == "y" {
            31_536_000.0
        } else {
            return Err(DateError(format!("`{input}`: unknown unit `{unit}`")));
        };
        secs += amount * size;
        rest = &tail[unit_len..];
    }
    // From the local wall-clock time, then back to an instant.
    Ok(Timestamp(clock.local_to_utc(clock.local_now() - secs.round() as i64)))
}

// ----- free text: fuzzytime and the general reader -----

/// A fuzzy date text, tried in this order:
/// 1. A time-ago text ([`timeago`]): one holding `ago`; `now` and `just now`.
/// 2. `today`, `yesterday` or `tomorrow` (`Today,` too), optionally followed by a time (with or
///    without `at`) and a zone; without a time, midnight.
/// 3. A day name followed by a time (`Wednesday at 15:30`): the most recent such day, today
///    included.
/// 4. Only digits: Unix seconds.
/// 5. Anything [`parse_loose`] reads.
///
/// The `UK` argument is ignored, as the format reference says Prowlarr does; numeric dates are
/// month first. All of this is **Probe**.
pub fn fuzzytime(input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
    let text = input.trim();
    // A text with `ago` goes to Prowlarr's time-ago reader; one without is no time-ago text
    // (observed, `dredgrprobefilter` rows 65 to 72: `an hour ago` now, `2 parsecs ago` 2 s,
    // `Uploaded 3 days ago` 3 days; `3 days` and `sometime` not read). **Probe**: `now`.
    if text.as_bytes().windows(3).any(|w| w.eq_ignore_ascii_case(b"ago")) {
        return timeago(text, clock);
    }
    if text.eq_ignore_ascii_case("now") || text.eq_ignore_ascii_case("just now") {
        return Ok(clock.now);
    }
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse::<i64>().map(Timestamp).or_else(|_| fail(format!("`{input}`: timestamp out of range")));
    }
    let lower = text.to_lowercase();
    let (first, rest) = lower.split_once(char::is_whitespace).unwrap_or((&lower, ""));
    // `Today, 22:30` (observed 2026-11-14, `dredgrprobefilter`).
    let first = first.strip_suffix(',').unwrap_or(first);
    let rest = rest.trim();
    let rest = rest.strip_prefix("at ").unwrap_or(rest).trim();
    let shift = match first {
        "today" => Some(0),
        "yesterday" => Some(-1),
        "tomorrow" => Some(1),
        _ => None,
    };
    let local_now = clock.local_now();
    if let Some(shift) = shift {
        let day = local_now.div_euclid(86_400) + shift;
        // A day word alone is that day's midnight, local time (observed 2026-11-14, `cargo xtask
        // corpus`, L3: comicat's `yesterday` was 00:00 the day before; the format reference
        // says the time of day is kept). **Probe**: `today` and `tomorrow` (assumed alike).
        if rest.is_empty() {
            return Ok(Timestamp(clock.local_to_utc(day * 86_400)));
        }
        // A zone after the time is honoured (observed 2026-11-14, `cargo xtask compare`,
        // `dredgrprobefilter`: `Today 22:30 +08:00` was 15:30 local, `today 08:05 -07:00` 16:05),
        // unlike a zone in a full date below. The day is the local one, not the text's (observed
        // the same way at 19:18 local, when it was already the next day at +08:00: `Today 22:30
        // +08:00` was 15:30 local that day). **Probe**: the local day or the UTC day.
        return match time_and_offset(rest) {
            Some((tod, Some(offset))) => Ok(Timestamp(day * 86_400 + tod - offset)),
            Some((tod, None)) => Ok(Timestamp(clock.local_to_utc(day * 86_400 + tod))),
            // Any other text the general reader reads, its zone honoured: the local time of day
            // of that instant, on the word's day; its date is dropped (observed 2026-11-18, `cargo
            // xtask corpus` L3: `Today 2026-07-15T22:30:05.000000Z` was 00:30:05 local
            // today, July's 22:30 UTC at summer time's +02:00; `Yesterday` the same the day
            // before; `Today 2026-01-03T08:05:09.000000Z` 09:05:09). **Probe**: a zone name or
            // no zone after the time alone (`Today 22:30 GMT`).
            None => {
                let at = parse_loose(rest, clock).map_err(|_| DateError(format!("`{input}`: unreadable time")))?;
                let tod = (at.0 + i64::from(clock.zone.offset_at(at.0))).rem_euclid(86_400);
                Ok(Timestamp(clock.local_to_utc(day * 86_400 + tod)))
            }
        };
    }
    if let Some(wd) = DAYS.iter().position(|d| first == d.to_lowercase() || first == d[..3].to_lowercase())
        && let Some(tod) = time_of_day(rest)
    {
        let today = local_now.div_euclid(86_400);
        let back = (i64::from(weekday(today)) - wd as i64).rem_euclid(7);
        return Ok(Timestamp(clock.local_to_utc((today - back) * 86_400 + tod)));
    }
    // Zones ignored, as the `date` field's reader ignores them (observed 2026-11-14, `cargo
    // xtask corpus`, L3: bitturk's `2026-07-15T22:30:05.000000Z` through `fuzzytime` was 22:30
    // local).
    parse_loose_local(text, clock)
}

/// A time of day as [`time_of_day`] reads it, optionally followed by an offset, spaced or not
/// (`22:30 +08:00`, `13:30:04+01:00`, `08:05 -0700`): seconds into the day, and the offset in
/// seconds east of UTC.
pub(crate) fn time_and_offset(text: &str) -> Option<(i64, Option<i64>)> {
    let t = text.trim();
    if let Some(i) = t.rfind(['+', '-'])
        && i > 0
        && let Some(tod) = time_of_day(&t[..i])
    {
        let sign = if t.as_bytes()[i] == b'+' { 1 } else { -1 };
        let digits: Vec<i64> = t[i + 1..].bytes().filter(|&b| b != b':').map(|b| if b.is_ascii_digit() { i64::from(b - b'0') } else { 99 }).collect();
        if t[i + 1..].matches(':').count() > 1 || digits.iter().any(|&d| d > 9) {
            return None;
        }
        let (h, m) = match digits.as_slice() {
            [h] => (*h, 0),
            [a, b] => (a * 10 + b, 0),
            [a, b, c, d] => (a * 10 + b, c * 10 + d),
            _ => return None,
        };
        if h > 14 || m > 59 {
            return None;
        }
        return Some((tod, Some(sign * (h * 3600 + m * 60))));
    }
    time_of_day(t).map(|tod| (tod, None))
}

/// `HH:mm`, `HH:mm:ss`, optionally with `am`/`pm`, as seconds into the day.
pub(crate) fn time_of_day(text: &str) -> Option<i64> {
    let t = text.trim().to_ascii_lowercase();
    let (t, pm) = if let Some(s) = t.strip_suffix("pm") {
        (s.trim_end().to_string(), Some(true))
    } else if let Some(s) = t.strip_suffix("am") {
        (s.trim_end().to_string(), Some(false))
    } else {
        (t, None)
    };
    let mut parts = t.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let s: i64 = match parts.next() {
        Some(s) => s.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() || m > 59 || s > 59 {
        return None;
    }
    let h = match pm {
        None if h <= 23 => h,
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        _ => return None,
    };
    Some(h * 3600 + m * 60 + s)
}

/// A general date reader for text with no known format. It recognises, in any order: a time
/// (`H:mm`, `H:mm:ss`, optional fraction, optional `am`/`pm`), an offset (`Z`, `GMT`, `UTC`,
/// `+hh`, `+hhmm`, `+hh:mm`), month names (full or three letters, `Sept`), day names (ignored),
/// the ISO `T`, and up to three numbers. Numbers are read as year-month-day when the first has
/// four digits, as day and year around a month name, otherwise month first (US order). A missing
/// year is the current one. This is also how the search flow reads the text the date filters
/// produce. **Probe**: Prowlarr's general date reading.
pub fn parse_loose(input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
    loose(input, clock, false)
}

/// [`parse_loose`], except that every zone is ignored, named (`Z`, `GMT`, `UTC`, `UT`) or numeric
/// (`+02:00`, `-0500`, `+1`), and the time is read as local time. This is how Prowlarr reads the
/// `date` field (observed on HTML pages: `2024-11-07T10:00:00+02:00`,
/// `Thu, 07 Nov 2024 10:00:00 -0500` and `... GMT` all came out as 10:00 local). An offset
/// seemed to be honoured in earlier probes only because they passed the text through a
/// setting, which Prowlarr's JSON layer turns into local time first ([`crate::json::setting_text`]).
pub fn parse_loose_local(input: &str, clock: &Clock<'_>) -> Result<Timestamp, DateError> {
    loose(input, clock, true)
}

/// Lower-case month and day names for [`loose`], full and three letters.
const MONTHS_LOWER: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
const DAYS_LOWER: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

/// Whether a run of characters spells `w`.
fn is_word(chars: &[char], w: &str) -> bool {
    chars.len() == w.len() && chars.iter().zip(w.bytes()).all(|(&c, b)| c == b as char)
}

/// The value of a run of ASCII digits; `None` when it does not fit an `i64` (as `str::parse`).
fn digits_value(chars: &[char]) -> Option<i64> {
    chars.iter().try_fold(0i64, |acc, c| acc.checked_mul(10)?.checked_add(i64::from(c.to_digit(10)?)))
}

fn loose(input: &str, clock: &Clock<'_>, zones_ignored: bool) -> Result<Timestamp, DateError> {
    // The lower-cased characters, on the stack for a date of usual length; no other memory is
    // needed on the way to a result. ASCII text (nearly every date) lower-cased byte by byte,
    // which gives the same characters as `char::to_lowercase` without its iterator.
    let text = input.trim();
    if text.is_ascii() {
        return with_chars(text.bytes().map(|b| char::from(b.to_ascii_lowercase())), |chars| loose_chars(chars, input, clock, zones_ignored));
    }
    with_chars(text.chars().flat_map(char::to_lowercase), |chars| loose_chars(chars, input, clock, zones_ignored))
}

fn loose_chars(chars: &[char], input: &str, clock: &Clock<'_>, zones_ignored: bool) -> Result<Timestamp, DateError> {
    let bad = || DateError(format!("`{input}` is not a date"));
    let mut i = 0;
    // Value and digit count of up to three numbers; a fourth makes the text no date.
    let mut numbers: [(i64, usize); 3] = [(0, 0); 3];
    let mut n_numbers = 0;
    let mut month_name: Option<u32> = None;
    let mut tod: Option<i64> = None;
    let mut offset: Option<i64> = None;
    let mut pm: Option<bool> = None;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &chars[start..i];
            if i < chars.len() && chars[i] == ':' && tod.is_none() {
                // A time.
                let mut parts = [digits_value(digits).ok_or_else(bad)?, 0, 0];
                let mut n_parts = 1;
                while i < chars.len() && chars[i] == ':' && n_parts < 3 {
                    i += 1;
                    let s = i;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i - s != 2 {
                        return Err(bad());
                    }
                    parts[n_parts] = digits_value(&chars[s..i]).ok_or_else(bad)?;
                    n_parts += 1;
                }
                if i < chars.len() && (chars[i] == '.' || chars[i] == ',') && n_parts == 3 {
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let (h, m, s) = (parts[0], parts[1], parts[2]);
                if h > 23 || m > 59 || s > 59 {
                    return Err(bad());
                }
                tod = Some(h * 3600 + m * 60 + s);
                continue;
            }
            // Ordinal suffixes: 1st, 2nd, 3rd, 4th.
            for suffix in [['s', 't'], ['n', 'd'], ['r', 'd'], ['t', 'h']] {
                if chars[i..].starts_with(&suffix) && !chars.get(i + 2).is_some_and(|c| c.is_alphabetic()) {
                    i += 2;
                    break;
                }
            }
            if n_numbers == numbers.len() {
                return Err(bad());
            }
            numbers[n_numbers] = (digits_value(digits).ok_or_else(bad)?, digits.len());
            n_numbers += 1;
            continue;
        }
        if (c == '+' || c == '-') && tod.is_some() && offset.is_none() && chars.get(i + 1).is_some_and(char::is_ascii_digit) {
            // An offset after the time.
            let sign = if c == '+' { 1 } else { -1 };
            i += 1;
            let s = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == ':') {
                i += 1;
            }
            let mut digits = [0i64; 4];
            let mut n = 0;
            for d in chars[s..i].iter().filter_map(|c| c.to_digit(10)) {
                if n == digits.len() {
                    return Err(bad());
                }
                digits[n] = i64::from(d);
                n += 1;
            }
            let (h, m) = match n {
                1 => (digits[0], 0),
                2 => (digits[0] * 10 + digits[1], 0),
                4 => (digits[0] * 10 + digits[1], digits[2] * 10 + digits[3]),
                _ => return Err(bad()),
            };
            if h > 14 || m > 59 {
                return Err(bad());
            }
            offset = Some(sign * (h * 3600 + m * 60));
            continue;
        }
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_alphabetic() {
                i += 1;
            }
            let word = &chars[start..i];
            if let Some(m) = MONTHS_LOWER.iter().position(|m| is_word(word, m) || is_word(word, &m[..3])) {
                month_name = Some(m as u32 + 1);
            } else if is_word(word, "sept") {
                month_name = Some(9);
            } else if DAYS_LOWER.iter().any(|d| is_word(word, d) || is_word(word, &d[..3])) || ["t", "at", "of", "the"].iter().any(|w| is_word(word, w)) {
            } else if is_word(word, "am") || is_word(word, "pm") {
                pm = Some(is_word(word, "pm"));
            } else if ["z", "gmt", "utc", "ut"].iter().any(|w| is_word(word, w)) {
                offset = Some(offset.unwrap_or(0));
            } else {
                return Err(bad());
            }
            continue;
        }
        // Separators.
        if c.is_whitespace() || ",./-".contains(c) {
            i += 1;
            continue;
        }
        return Err(bad());
    }
    let numbers = &numbers[..n_numbers];
    // Read, so that the text must still be well formed, but not applied.
    let offset = if zones_ignored { None } else { offset };
    if let (Some(pm), Some(t)) = (pm, tod) {
        let h = t / 3600;
        if !(1..=12).contains(&h) {
            return Err(bad());
        }
        tod = Some(t - h * 3600 + (h % 12 + if pm { 12 } else { 0 }) * 3600);
    }
    // "Today" is the local date, whatever the offset, as for formats (assumed alike; observed for
    // `dateparse`, see the module notes).
    let today = Civil::from_secs(clock.local_now());
    let year_of = |(v, n): (i64, usize)| if n <= 2 { two_digit_year(v) } else { v };
    let (year, month, day) = match (month_name, numbers) {
        (Some(m), [d]) => (today.year, i64::from(m), d.0),
        (Some(m), [a, b]) if a.1 >= 3 => (year_of(*a), i64::from(m), b.0),
        (Some(m), [a, b]) => (year_of(*b), i64::from(m), a.0),
        (None, [a, b, c]) if a.1 == 4 => (a.0, b.0, c.0),
        (None, [a, b, c]) => (year_of(*c), a.0, b.0),
        (None, [a, b]) if a.1 == 4 => (a.0, b.0, 1),
        (None, [a, b]) => (today.year, a.0, b.0),
        (None, []) if tod.is_some() => (today.year, i64::from(today.month), i64::from(today.day)),
        _ => return Err(bad()),
    };
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 || day > i64::from(days_in_month(year, month as u32)) {
        return Err(bad());
    }
    let local = days_from_civil(year, month as u32, day as u32) * 86_400 + tod.unwrap_or(0);
    Ok(Timestamp(match offset {
        Some(o) => local - o,
        None => clock.local_to_utc(local),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mon, 18 Sep 2017 19:17:24 UTC, the format reference's "now".
    const NOW: i64 = 1_505_762_244;

    fn clock(zone: &dyn Zone) -> Clock<'_> {
        Clock { now: Timestamp(NOW), zone }
    }

    fn ts(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Timestamp {
        Timestamp(Civil { year: y, month: mo, day: d, hour: h, minute: mi, second: s }.to_secs())
    }

    fn parse(format: &str, input: &str) -> Result<Timestamp, DateError> {
        DateFormat::new(format).unwrap().parse(input, &clock(&UTC))
    }

    #[test]
    fn calendar_round_trips() {
        for days in [-800_000, -1, 0, 1, 59, 60, 365, 10_957, 17_427, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday(0), 4);
        assert_eq!(format_local(Timestamp(NOW), &UTC), "Mon, 18 Sep 2017 19:17:24 +0");
        assert_eq!(format_local(Timestamp(NOW), &FixedZone(7200)), "Mon, 18 Sep 2017 21:17:24 +2");
        assert_eq!(format_local(Timestamp(NOW), &FixedZone(-36_000)), "Mon, 18 Sep 2017 09:17:24 -10");
        let mut utc = String::new();
        push_utc(Timestamp(NOW), &mut utc);
        assert_eq!(utc, "Mon, 18 Sep 2017 19:17:24 +0");
        // Written as the formatter writes it, across the years (four digits and not), the
        // zones' signs and one- and two-digit hours (no longer digit by digit).
        for offset in [3600i32, 0, -1800, -36_000, 50_400] {
            let mut t = -70_000_000_000i64;
            while t < 300_000_000_000 {
                let local = t + i64::from(offset);
                let c = Civil::from_secs(local);
                let wd = weekday(local.div_euclid(86_400)) as usize;
                let want = format!(
                    "{}, {:02} {} {:04} {:02}:{:02}:{:02} {}{}",
                    &DAYS[wd][..3],
                    c.day,
                    &MONTHS[c.month as usize - 1][..3],
                    c.year,
                    c.hour,
                    c.minute,
                    c.second,
                    if offset < 0 { '-' } else { '+' },
                    offset.unsigned_abs() / 3600
                );
                assert_eq!(format_local(Timestamp(t), &FixedZone(offset)), want, "{t} {offset}");
                t += 7_777_777;
            }
        }
    }

    #[test]
    fn dateparse_reads_the_common_formats() {
        assert_eq!(parse("yyyy-MM-dd HH:mm:ss zzz", "2017-09-18 19:17:24 +00:00"), Ok(ts(2017, 9, 18, 19, 17, 24)));
        assert_eq!(parse("yyyy-MM-dd HH:mm:ss zzz", "2017-09-18 21:17:24 +02:00"), Ok(ts(2017, 9, 18, 19, 17, 24)));
        assert_eq!(parse("yyyy-MM-dd HH:mm:ss zzz", "2017-09-18 21:17:24 +0200"), Ok(ts(2017, 9, 18, 19, 17, 24)));
        assert_eq!(parse("yyyy-MM-ddHH:mm:ss zzz", "2017-09-1819:17:24 -07:00"), Ok(ts(2017, 9, 19, 2, 17, 24)));
        assert_eq!(parse("ddd, dd MMM yyyy HH:mm:ss zzz", "Mon, 18 Sep 2017 19:17:24 +00:00"), Ok(ts(2017, 9, 18, 19, 17, 24)));
        assert_eq!(parse("MMM d yyyy hh:mm tt", "sep 8 2017 07:05 PM"), Ok(ts(2017, 9, 8, 19, 5, 0)));
        assert_eq!(parse("MMM d yyyy hh:mm tt", "Sep 8 2017 12:05 AM"), Ok(ts(2017, 9, 8, 0, 5, 0)));
        assert_eq!(parse("dd/MM/yy HH:mm zzz", "08/09/17 07:05 +01:00"), Ok(ts(2017, 9, 8, 6, 5, 0)));
        assert_eq!(parse("MMMM dd yyyy HH:mm:ss", "September 08 2017 07:05:00"), Ok(ts(2017, 9, 8, 7, 5, 0)));
        assert_eq!(parse("d.M.yyyy  HH:mm zzz", "8.9.2017  07:05 +00:00"), Ok(ts(2017, 9, 8, 7, 5, 0)));
        assert_eq!(parse("'Uploaded' yyyy", "Uploaded 2017"), Ok(ts(2017, 1, 1, 0, 0, 0)));
    }

    #[test]
    fn dateparse_is_exact() {
        // Two letters need two digits; a single space is a single space; nothing may be left.
        assert!(parse("dd/MM/yyyy", "8/09/2017").is_err());
        assert!(parse("dd MM yyyy", "08  09 2017").is_err());
        assert!(parse("dd/MM/yyyy", "08/09/2017 ").is_err());
        assert!(parse("dd/MM/yyyy", " 08/09/2017").is_err());
        // Out of range, wrong day name, contradicting designator.
        assert!(parse("dd/MM/yyyy", "31/09/2017").is_err());
        assert!(parse("ddd dd/MM/yyyy", "Tue 18/09/2017").is_err());
        assert!(parse("HH:mm tt", "09:00 PM").is_err());
        assert!(parse("hh:mm", "13:00").is_err());
        assert!(parse("yyyy-MM-dd zzz", "2017-09-18 +01").is_err());
        assert!(DateFormat::new("yyyy g").is_err());
        assert!(DateFormat::new("'open").is_err());
    }

    #[test]
    fn dateparse_fills_missing_parts_like_dotnet() {
        // Time only: the local date (the 18th in UTC), though at +05:00 it is already the 19th.
        assert_eq!(parse("HH:mm zzz", "23:30 +05:00"), Ok(ts(2017, 9, 18, 18, 30, 0)));
        assert_eq!(parse("HH:mm zzz", "01:00 +05:00"), Ok(ts(2017, 9, 17, 20, 0, 0)));
        assert_eq!(parse("HH:mm zzz", "10:00 -05:00"), Ok(ts(2017, 9, 18, 15, 0, 0)));
        // No year: this year.
        assert_eq!(parse("MM/dd HH:mm", "01/31 10:00"), Ok(ts(2017, 1, 31, 10, 0, 0)));
        // Year only: 1 January.
        assert_eq!(parse("yyyy", "2001"), Ok(ts(2001, 1, 1, 0, 0, 0)));
    }

    #[test]
    fn local_time_uses_the_clock_zone() {
        let cet = FixedZone(3600);
        let f = DateFormat::new("yyyy-MM-dd HH:mm").unwrap();
        assert_eq!(f.parse("2017-09-18 20:00", &clock(&cet)), Ok(ts(2017, 9, 18, 19, 0, 0)));
    }

    #[test]
    fn two_digit_years() {
        assert_eq!(parse("yy", "49"), Ok(ts(2049, 1, 1, 0, 0, 0)));
        assert_eq!(parse("yy", "50"), Ok(ts(1950, 1, 1, 0, 0, 0)));
    }

    /// The rig's zone in 2026: summer time from 29 March to 25 October, 01:00 UTC.
    struct Cet;
    impl Zone for Cet {
        fn offset_at(&self, utc: i64) -> i32 {
            if (1_774_746_000..1_792_890_000).contains(&utc) { 7200 } else { 3600 }
        }
    }

    #[test]
    fn eu_zone_switches_as_the_rigs_zone() {
        for utc in [1_774_745_999, 1_774_746_000, 1_783_686_896, 1_792_889_999, 1_792_890_000, 1_795_016_799] {
            assert_eq!(EuZone(3600).offset_at(utc), Cet.offset_at(utc), "{utc}");
            assert_eq!(EuZone(7200).offset_at(utc), Cet.offset_at(utc) + 3600, "{utc}");
        }
    }

    /// Prowlarr's reader (`cargo xt compare`, `dredgrprobefilter`), on its recorded
    /// clock: 2026-11-18 16:46:39 in the rig's zone, after the end of summer time.
    #[test]
    fn timeago_as_prowlarr_reads_it() {
        let now = 1_795_016_799;
        let c = Clock { now: Timestamp(now), zone: &Cet };
        let at = |t: &str| timeago(t, &c).map(|t| t.0);
        // Sat, 19 Sep 2026 16:46:39 +0200: 60 days of wall clock, not two calendar months.
        assert_eq!(at("2 months ago"), Ok(1_789_829_199));
        assert_eq!(at("2 mo ago"), Ok(1_789_829_199));
        assert_eq!(at("60 days ago"), Ok(1_789_829_199));
        // Mon, 19 Oct 2026 16:46:39 +0200.
        assert_eq!(at("1 month ago"), Ok(1_792_421_199));
        assert_eq!(at("1 year ago"), Ok(now - 365 * 86_400));
        // Wed, 23 Sep 2026 16:46:39 +0200; Tue, 20 Oct 2026 23:58:39 +0200.
        assert_eq!(at("8 weeks ago"), Ok(1_790_174_799));
        assert_eq!(at("4.1 weeks ago"), Ok(1_792_533_519));
        assert_eq!(at("1.5 months ago"), Ok(1_791_125_199));
        assert_eq!(at("3 hours ago"), Ok(now - 3 * 3600));
        assert_eq!(at("1 day 2 hours ago"), Ok(now - 86_400 - 7200));
        assert_eq!(at("Uploaded 3 days ago"), Ok(now - 3 * 86_400));
        assert_eq!(at("3 days"), Ok(now - 3 * 86_400));
        for t in ["an hour ago", "yesterday", "sometime", "just now"] {
            assert_eq!(at(t), Ok(now), "{t}");
        }
        assert_eq!(at("2 parsecs ago"), Ok(now - 2));
        assert!(at("2 xyz ago").is_err());
    }

    #[test]
    fn fuzzytime_forms_from_the_reference() {
        let c = clock(&UTC);
        // Midnight, as Prowlarr gives it; the reference keeps the time of day.
        assert_eq!(fuzzytime("Yesterday", &c), Ok(ts(2017, 9, 17, 0, 0, 0)));
        assert_eq!(fuzzytime("Today, 22:30", &c), Ok(ts(2017, 9, 18, 22, 30, 0)));
        assert_eq!(fuzzytime("Today 22:30 +08:00", &c), Ok(ts(2017, 9, 18, 14, 30, 0)));
        assert_eq!(fuzzytime("today 08:05 -0700", &c), Ok(ts(2017, 9, 18, 15, 5, 0)));
        assert_eq!(fuzzytime("Today 10:30", &c), Ok(ts(2017, 9, 18, 10, 30, 0)));
        assert_eq!(fuzzytime("yesterday at 11:30 pm", &c), Ok(ts(2017, 9, 17, 23, 30, 0)));
        assert_eq!(fuzzytime("1505788002", &c), Ok(Timestamp(1_505_788_002)));
        assert_eq!(fuzzytime("01-31", &c), Ok(ts(2017, 1, 31, 0, 0, 0)));
        assert_eq!(fuzzytime("1 Jan", &c), Ok(ts(2017, 1, 1, 0, 0, 0)));
        assert_eq!(fuzzytime("Wednesday at 15:30", &c), Ok(ts(2017, 9, 13, 15, 30, 0)));
        assert_eq!(fuzzytime("Monday at 15:30", &c), Ok(ts(2017, 9, 18, 15, 30, 0)));
        // 365-day years: 2016 had 366 days.
        assert_eq!(fuzzytime("4 years ago", &c), Ok(ts(2013, 9, 19, 19, 17, 24)));
        assert!(fuzzytime("3 days", &c).is_err(), "no `ago`: no time-ago text");
        assert!(fuzzytime("not a date", &c).is_err());
    }

    /// A day word before a full date and time (corpus L3: the goldens of bitturk,
    /// abtorrents, btnext, korsar, torrent-turk, turktorrent), on that run's clock, Wed 18 Nov
    /// 2026 20:03:23 +01:00: that instant's local time of day on the word's day, its date
    /// dropped.
    #[test]
    fn fuzzytime_day_word_before_a_full_date() {
        let c = Clock { now: Timestamp(1_795_028_603), zone: &Cet };
        let at = |t: &str| fuzzytime(t, &c).map(|t| t.0);
        // Wed, 18 Nov 2026 00:30:05 +0100: 22:30:05 UTC in July is 00:30:05 at +02:00.
        assert_eq!(at("Today 2026-07-15T22:30:05.000000Z"), Ok(1_794_958_205));
        assert_eq!(at("Today at 2026-07-15T22:30:05.000000Z"), Ok(1_794_958_205));
        // Wed, 18 Nov 2026 00:59:59 +0100.
        assert_eq!(at("Today 2026-11-10T23:59:59.000000Z"), Ok(1_794_959_999));
        // Wed, 18 Nov 2026 09:05:09 +0100.
        assert_eq!(at("Today 2026-01-03T08:05:09.000000Z"), Ok(1_794_989_109));
        // Tue, 17 Nov 2026 00:30:05 +0100.
        assert_eq!(at("Yesterday 2026-07-15T22:30:05.000000Z"), Ok(1_794_871_805));
        assert!(at("Today sometime").is_err());
    }

    #[test]
    fn loose_reads_common_shapes_and_its_own_output() {
        // ASCII text is lower-cased byte by byte: the same characters as `to_lowercase`.
        for b in 0..=127u8 {
            assert_eq!(char::from(b).to_lowercase().collect::<String>(), char::from(b.to_ascii_lowercase()).to_string());
        }
        assert_eq!(parse_loose("  MON, 18 SEP 2017 19:17:24 GMT ", &clock(&UTC)), Ok(ts(2017, 9, 18, 19, 17, 24)));
        let c = clock(&UTC);
        let t = ts(2017, 9, 18, 19, 17, 24);
        assert_eq!(parse_loose_local(&format_local(t, c.zone), &c), Ok(t));
        assert_eq!(parse_loose("2017-09-18T19:17:24Z", &c), Ok(t));
        assert_eq!(parse_loose("2017-09-18 21:17:24 +02:00", &c), Ok(t));
        assert_eq!(parse_loose("Mon, 18 Sep 2017 19:17:24 GMT", &c), Ok(t));
        assert_eq!(parse_loose("September 18th, 2017 7:17:24 pm", &c), Ok(t));
        assert_eq!(parse_loose("09/18/2017 19:17:24", &c), Ok(t));
        assert_eq!(parse_loose("18 Sep 17", &c), Ok(ts(2017, 9, 18, 0, 0, 0)));
        assert!(parse_loose("31/31/2017", &c).is_err());
        assert!(parse_loose("hello", &c).is_err());
        // Every zone ignored, the time read as local.
        let cet = FixedZone(3600);
        let c = clock(&cet);
        let ten_local = ts(2024, 11, 7, 9, 0, 0);
        for text in ["2024-11-07T10:00:00+02:00", "2024-11-07T10:00:00Z", "Thu, 07 Nov 2024 10:00:00 -0500", "Thu, 07 Nov 2024 10:00:00 GMT", "2024-11-07 10:00:00 +1", "10:00 07 Nov 2024 +02:00"] {
            assert_eq!(parse_loose_local(text, &c), Ok(ten_local), "{text}");
            assert_eq!(parse_local_form("Thu, 07 Nov 2024 10:00:00 +2", &c), Some(ten_local));
        }
    }
}
