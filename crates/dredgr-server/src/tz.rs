//! The host's time zone, read from the system's TZif data (`TZ`, else `/etc/localtime`); on
//! Windows, which has no TZif files, from the system's rule (`GetDynamicTimeZoneInformation`).
//!
//! Prowlarr reads zone-less dates and writes `pubDate` in its host's zone (observed), so dredgr
//! needs the same zone, with its daylight-saving rules, for every instant. The zone database
//! format is RFC 8536: transition times, then a POSIX `TZ` rule for instants after the last one.
//! A zone that cannot be read is UTC, and the server says so at start.

use dredgr_engine::date::{self, Zone};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalZone {
    pub name: String,
    /// Transition instants (UTC seconds) and the offset in effect from each one on.
    transitions: Vec<(i64, i32)>,
    /// Offset before the first transition.
    initial: i32,
    /// Rule for instants after the last transition (and the whole zone for a bare `TZ` rule).
    rule: Option<Rule>,
}

impl Zone for LocalZone {
    fn offset_at(&self, utc: i64) -> i32 {
        match self.transitions.partition_point(|(t, _)| *t <= utc) {
            0 if self.transitions.is_empty() => self.rule.as_ref().map_or(self.initial, |r| r.offset_at(utc)),
            0 => self.initial,
            n if n == self.transitions.len() => {
                self.rule.as_ref().map_or(self.transitions[n - 1].1, |r| r.offset_at(utc))
            }
            n => self.transitions[n - 1].1,
        }
    }
}

impl LocalZone {
    pub fn utc() -> LocalZone {
        LocalZone { name: "UTC".into(), transitions: Vec::new(), initial: 0, rule: None }
    }

    /// A zone of one fixed offset from UTC, in seconds (tests: a recording's host zone).
    #[cfg(test)]
    pub(crate) fn fixed(offset_s: i32) -> LocalZone {
        LocalZone { name: format!("UTC{offset_s:+}s"), transitions: Vec::new(), initial: offset_s, rule: None }
    }

    /// The host's zone: `TZ` (a zone name, a file path or a POSIX rule), else `/etc/localtime`
    /// (Windows: the system's zone).
    pub fn from_host() -> Result<LocalZone, String> {
        match std::env::var("TZ") {
            Ok(tz) if !tz.is_empty() => {
                let tz = tz.strip_prefix(':').unwrap_or(&tz);
                let path = if tz.starts_with('/') { tz.to_string() } else { format!("/usr/share/zoneinfo/{tz}") };
                match std::fs::read(&path) {
                    Ok(bytes) => LocalZone::from_tzif(tz, &bytes),
                    Err(_) => {
                        let rule =
                            Rule::parse(tz).ok_or_else(|| format!("TZ={tz}: neither a zone file nor a POSIX rule"))?;
                        Ok(LocalZone {
                            name: tz.to_string(),
                            transitions: Vec::new(),
                            initial: rule.std,
                            rule: Some(rule),
                        })
                    }
                }
            }
            #[cfg(windows)]
            _ => windows::system_zone(),
            #[cfg(not(windows))]
            _ => {
                let bytes = std::fs::read("/etc/localtime").map_err(|e| format!("/etc/localtime: {e}"))?;
                let name = std::fs::read_link("/etc/localtime")
                    .ok()
                    .and_then(|p| p.to_str().and_then(|s| s.split("zoneinfo/").nth(1)).map(str::to_string))
                    .unwrap_or_else(|| "/etc/localtime".into());
                LocalZone::from_tzif(&name, &bytes)
            }
        }
    }

    /// Read a TZif file (versions 1 to 4).
    pub fn from_tzif(name: &str, b: &[u8]) -> Result<LocalZone, String> {
        let bad = |m: &str| format!("{name}: not a TZif file ({m})");
        let header = |b: &[u8]| -> Result<[usize; 6], String> {
            if b.len() < 44 || &b[..4] != b"TZif" {
                return Err(bad("header"));
            }
            let mut c = [0usize; 6];
            for (i, v) in c.iter_mut().enumerate() {
                let o = 20 + i * 4;
                *v = u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
            }
            Ok(c)
        };
        // A data block's length from its counts and its times' size; checked, since four-byte
        // counts overflow a 32-bit system's sizes: a corrupt file is refused there too.
        let len = |[isut, isstd, leap, time, typ, chars]: [usize; 6], tsize: usize| -> Option<usize> {
            let parts =
                [time.checked_mul(tsize + 1)?, typ.checked_mul(6)?, chars, leap.checked_mul(tsize + 4)?, isstd, isut];
            parts.into_iter().try_fold(0usize, usize::checked_add)
        };
        let counts = header(b)?;
        let version = b[4];
        let (data, wide, counts) = if version >= b'2' {
            let v1_len = len(counts, 4).ok_or_else(|| bad("counts"))?;
            let second = &b.get(v1_len.saturating_add(44)..).ok_or_else(|| bad("truncated"))?;
            (&second[44..], true, header(second)?)
        } else {
            (&b[44..], false, counts)
        };
        let tsize = if wide { 8 } else { 4 };
        let need = len(counts, tsize).ok_or_else(|| bad("counts"))?;
        if data.len() < need {
            return Err(bad("truncated data"));
        }
        let [_, _, _, time, typ, _] = counts;
        let read_time = |i: usize| -> i64 {
            let o = i * tsize;
            if wide {
                i64::from_be_bytes(data[o..o + 8].try_into().expect("8 bytes"))
            } else {
                i64::from(i32::from_be_bytes(data[o..o + 4].try_into().expect("4 bytes")))
            }
        };
        let idx = &data[time * tsize..time * (tsize + 1)];
        let types_at = time * (tsize + 1);
        let utoff = |t: usize| -> Result<(i32, bool), String> {
            let o = types_at + t * 6;
            if t >= typ {
                return Err(bad("type index"));
            }
            Ok((i32::from_be_bytes(data[o..o + 4].try_into().expect("4 bytes")), data[o + 4] != 0))
        };
        let mut transitions = Vec::with_capacity(time);
        for (i, &t) in idx.iter().enumerate() {
            transitions.push((read_time(i), utoff(t as usize)?.0));
        }
        // Before the first transition: the first standard-time type (RFC 8536 3.2), else type 0.
        let initial =
            (0..typ).map(utoff).find(|t| t.as_ref().is_ok_and(|(_, dst)| !dst)).unwrap_or_else(|| utoff(0))?.0;
        let rule = if wide {
            let footer = &data[need..];
            let text = std::str::from_utf8(footer).unwrap_or("").trim_matches('\n');
            if text.is_empty() { None } else { Some(Rule::parse(text).ok_or_else(|| bad("footer rule"))?) }
        } else {
            None
        };
        Ok(LocalZone { name: name.to_string(), transitions, initial, rule })
    }
}

/// A POSIX `TZ` rule: standard offset, and optionally a daylight offset with its start and end.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    /// Seconds east of UTC.
    std: i32,
    dst: Option<(i32, When, When)>,
}

/// A transition date and the local time of day it happens at (seconds, may be negative or over
/// 24 hours in TZif version 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    /// `Mm.w.d`: day `d` (0 Sunday) of week `w` (5 the last) of month `m`.
    Month(u32, u32, u32, i32),
    /// `Jn`: day 1 to 365, February 29 never counted.
    Julian1(u32, i32),
    /// `n`: day 0 to 365, February 29 counted in leap years.
    Julian0(u32, i32),
}

impl Rule {
    fn parse(s: &str) -> Option<Rule> {
        let mut p = s;
        skip_name(&mut p)?;
        let std = -parse_offset(&mut p)?;
        if p.is_empty() {
            return Some(Rule { std, dst: None });
        }
        skip_name(&mut p)?;
        let dst_off = if p.starts_with(',') || p.is_empty() { std + 3600 } else { -parse_offset(&mut p)? };
        let (start, end) = if p.is_empty() {
            (When::Month(3, 2, 0, 7200), When::Month(11, 1, 0, 7200))
        } else {
            p = p.strip_prefix(',')?;
            let start = parse_when(&mut p)?;
            p = p.strip_prefix(',')?;
            let end = parse_when(&mut p)?;
            (start, end)
        };
        p.is_empty().then_some(Rule { std, dst: Some((dst_off, start, end)) })
    }

    fn offset_at(&self, utc: i64) -> i32 {
        let Some((dst, start, end)) = self.dst else { return self.std };
        let year = date::civil_from_days((utc + i64::from(self.std)).div_euclid(86_400)).0;
        // A transition at local time `t` of `day` happens at UTC `t - offset in effect before it`.
        let begins = day_of(start, year) * 86_400 + i64::from(when_time(start)) - i64::from(self.std);
        let ends = day_of(end, year) * 86_400 + i64::from(when_time(end)) - i64::from(dst);
        let in_dst = if begins < ends { begins <= utc && utc < ends } else { !(ends <= utc && utc < begins) };
        if in_dst { dst } else { self.std }
    }
}

/// A Windows transition date (`SYSTEMTIME` as `TIME_ZONE_INFORMATION` uses it).
#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
struct WinDate {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

/// The rule of a Windows zone: offsets as biases (minutes west of UTC; standard is `bias +
/// std_bias`, daylight `bias + dst_bias`), daylight saving from `dst_date` to `std_date`, each
/// in the local time in effect before it, as POSIX's. A month of 0: no daylight saving. A year
/// of 0: the `day`-th (5 the last) `day_of_week` of the month, every year (POSIX `Mm.w.d`); else
/// that date (taken as its day of the year, every year).
#[cfg(any(windows, test))]
fn rule_from_windows(bias: i32, std_bias: i32, dst_bias: i32, std_date: WinDate, dst_date: WinDate) -> Option<Rule> {
    let std = -(bias + std_bias) * 60;
    if std_date.month == 0 || dst_date.month == 0 {
        return Some(Rule { std, dst: None });
    }
    let when = |d: WinDate| -> Option<When> {
        let time = i32::from(d.hour) * 3600 + i32::from(d.minute) * 60 + i32::from(d.second);
        let (m, wd, day) = (u32::from(d.month), u32::from(d.day_of_week), u32::from(d.day));
        if !(1..=12).contains(&m) {
            return None;
        }
        if d.year == 0 {
            return ((1..=5).contains(&day) && wd <= 6).then_some(When::Month(m, day, wd, time));
        }
        let y = i64::from(d.year);
        let n = date::days_from_civil(y, m, day) - date::days_from_civil(y, 1, 1);
        (1..=31).contains(&day).then_some(When::Julian0(n as u32, time))
    };
    Some(Rule { std, dst: Some((-(bias + dst_bias) * 60, when(dst_date)?, when(std_date)?)) })
}

#[cfg(windows)]
mod windows {
    use super::{LocalZone, WinDate};
    use windows_sys::Win32::{
        Foundation::SYSTEMTIME,
        System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation},
    };

    /// The system's zone, with its daylight-saving rule of this year (none if the user turned
    /// the automatic adjustment off); named by its key (`W. Europe Standard Time`).
    pub(super) fn system_zone() -> Result<LocalZone, String> {
        // SAFETY: a zeroed record is valid; the call writes it only.
        let mut z: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { GetDynamicTimeZoneInformation(&mut z) } == u32::MAX {
            return Err(format!("the system's time zone: {}", std::io::Error::last_os_error()));
        }
        let date = |s: SYSTEMTIME| WinDate {
            year: s.wYear,
            month: s.wMonth,
            day_of_week: s.wDayOfWeek,
            day: s.wDay,
            hour: s.wHour,
            minute: s.wMinute,
            second: s.wSecond,
        };
        let (mut std_date, dst_date) = (date(z.StandardDate), date(z.DaylightDate));
        if z.DynamicDaylightTimeDisabled {
            std_date.month = 0;
        }
        let key = String::from_utf16_lossy(&z.TimeZoneKeyName);
        let name = key.trim_end_matches('\0');
        let rule = super::rule_from_windows(z.Bias, z.StandardBias, z.DaylightBias, std_date, dst_date)
            .ok_or_else(|| format!("the system's time zone {name}: a rule out of range"))?;
        Ok(LocalZone {
            name: if name.is_empty() { "Windows".into() } else { name.to_string() },
            transitions: Vec::new(),
            initial: rule.std,
            rule: Some(rule),
        })
    }
}

fn when_time(w: When) -> i32 {
    match w {
        When::Month(_, _, _, t) | When::Julian1(_, t) | When::Julian0(_, t) => t,
    }
}

/// Days since the epoch of a rule's date in `year`.
fn day_of(w: When, year: i64) -> i64 {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match w {
        When::Month(m, week, wd, _) => {
            let first = date::days_from_civil(year, m, 1);
            let first_wd = (first + 4).rem_euclid(7) as u32; // 1970-01-01 was a Thursday
            let mut day = 1 + (wd + 7 - first_wd) % 7 + (week - 1) * 7;
            let len = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m as usize - 1];
            while day > len {
                day -= 7;
            }
            first + i64::from(day) - 1
        }
        When::Julian1(n, _) => {
            let jan1 = date::days_from_civil(year, 1, 1);
            jan1 + i64::from(n) - 1 + i64::from(leap && n >= 60)
        }
        When::Julian0(n, _) => date::days_from_civil(year, 1, 1) + i64::from(n),
    }
}

fn skip_name(p: &mut &str) -> Option<()> {
    if let Some(rest) = p.strip_prefix('<') {
        let end = rest.find('>')?;
        *p = &rest[end + 1..];
        return Some(());
    }
    let n = p.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(p.len());
    if n < 3 {
        return None;
    }
    *p = &p[n..];
    Some(())
}

/// `[+-]hh[:mm[:ss]]` in seconds, POSIX sign (positive is west).
fn parse_offset(p: &mut &str) -> Option<i32> {
    let sign = match p.as_bytes().first()? {
        b'-' => {
            *p = &p[1..];
            -1
        }
        b'+' => {
            *p = &p[1..];
            1
        }
        _ => 1,
    };
    let mut total = 0i32;
    for (i, mult) in [3600, 60, 1].into_iter().enumerate() {
        if i > 0 {
            match p.strip_prefix(':') {
                Some(rest) => *p = rest,
                None => break,
            }
        }
        let n = p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len());
        if n == 0 {
            return None;
        }
        total += p[..n].parse::<i32>().ok()? * mult;
        *p = &p[n..];
    }
    Some(sign * total)
}

fn parse_when(p: &mut &str) -> Option<When> {
    let num = |p: &mut &str| -> Option<u32> {
        let n = p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len());
        let v = p[..n].parse().ok()?;
        *p = &p[n..];
        Some(v)
    };
    let date = if let Some(rest) = p.strip_prefix('M') {
        *p = rest;
        let m = num(p)?;
        *p = p.strip_prefix('.')?;
        let w = num(p)?;
        *p = p.strip_prefix('.')?;
        let d = num(p)?;
        ((1..=12).contains(&m) && (1..=5).contains(&w) && d <= 6).then_some(When::Month(m, w, d, 7200))?
    } else if let Some(rest) = p.strip_prefix('J') {
        *p = rest;
        When::Julian1(num(p)?, 7200)
    } else {
        When::Julian0(num(p)?, 7200)
    };
    let time = match p.strip_prefix('/') {
        Some(rest) => {
            *p = rest;
            // A transition time uses the offset syntax with the ordinary sign.
            parse_offset(p)?
        }
        None => 7200,
    };
    Some(match date {
        When::Month(m, w, d, _) => When::Month(m, w, d, time),
        When::Julian1(n, _) => When::Julian1(n, time),
        When::Julian0(n, _) => When::Julian0(n, time),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_zone(s: &str) -> LocalZone {
        let rule = Rule::parse(s).unwrap_or_else(|| panic!("{s}"));
        LocalZone { name: s.into(), transitions: Vec::new(), initial: rule.std, rule: Some(rule) }
    }

    #[test]
    fn posix_rules() {
        let cet = rule_zone("CET-1CEST,M3.5.0,M10.5.0/3");
        // 2024-03-31 00:59:59 and 01:00:00 UTC; 2024-10-27 00:59:59 and 01:00:00 UTC.
        assert_eq!(cet.offset_at(1_711_846_799), 3600);
        assert_eq!(cet.offset_at(1_711_846_800), 7200);
        assert_eq!(cet.offset_at(1_729_990_799), 7200);
        assert_eq!(cet.offset_at(1_729_990_800), 3600);
        let ny = rule_zone("EST5EDT,M3.2.0,M11.1.0");
        assert_eq!(ny.offset_at(1_720_000_000), -4 * 3600, "July");
        assert_eq!(ny.offset_at(1_736_000_000), -5 * 3600, "January");
        let syd = rule_zone("AEST-10AEDT,M10.1.0,M4.1.0/3");
        assert_eq!(syd.offset_at(1_736_000_000), 11 * 3600, "January is summer");
        assert_eq!(syd.offset_at(1_720_000_000), 10 * 3600, "July is winter");
        assert_eq!(rule_zone("<+0530>-5:30").offset_at(0), 19_800);
        assert_eq!(rule_zone("UTC0").offset_at(0), 0);
    }

    /// Windows' zone records as the POSIX rules of the same zones: W. Europe
    /// (daylight from the last Sunday of March, 02:00 standard time, to the last Sunday of
    /// October, 03:00 daylight time), Eastern, AUS Eastern (summer across the new year), India
    /// (no daylight saving: month 0) and one with an absolute date.
    #[test]
    fn windows_zone_records_are_the_posix_rules() {
        let d =
            |month, day_of_week, day, hour| WinDate { year: 0, month, day_of_week, day, hour, minute: 0, second: 0 };
        let zone = |bias, std_date, dst_date| {
            let rule = rule_from_windows(bias, 0, -60, std_date, dst_date).expect("rule");
            LocalZone { name: "w".into(), transitions: Vec::new(), initial: rule.std, rule: Some(rule) }
        };
        let cases = [
            (zone(-60, d(10, 0, 5, 3), d(3, 0, 5, 2)), "CET-1CEST,M3.5.0,M10.5.0/3"),
            (zone(300, d(11, 0, 1, 2), d(3, 0, 2, 2)), "EST5EDT,M3.2.0,M11.1.0"),
            (zone(-600, d(4, 0, 1, 3), d(10, 0, 1, 2)), "AEST-10AEDT,M10.1.0,M4.1.0/3"),
            (zone(-330, d(0, 0, 0, 0), d(0, 0, 0, 0)), "<+0530>-5:30"),
        ];
        for (got, posix) in cases {
            let want = rule_zone(posix);
            for t in (1_700_000_000..1_800_000_000).step_by(1_799) {
                assert_eq!(got.offset_at(t), want.offset_at(t), "{posix} at {t}");
            }
            for t in [1_711_846_799, 1_711_846_800, 1_729_990_799, 1_729_990_800] {
                assert_eq!(got.offset_at(t), want.offset_at(t), "{posix} at {t}");
            }
        }
        // An absolute date: 2024-03-31 and 2024-10-27, as days 90 and 300 of the year.
        let abs = |month, day, hour| WinDate { year: 2024, month, day_of_week: 0, day, hour, minute: 0, second: 0 };
        let rule = rule_from_windows(-60, 0, -60, abs(10, 27, 3), abs(3, 31, 2)).expect("rule");
        assert_eq!(rule, Rule { std: 3600, dst: Some((7200, When::Julian0(90, 7200), When::Julian0(300, 10_800))) });
        assert_eq!(rule_from_windows(-60, 0, -60, d(13, 0, 5, 3), d(3, 0, 5, 2)), None, "month 13");
        assert_eq!(rule_from_windows(-60, 0, -60, d(10, 0, 6, 3), d(3, 0, 5, 2)), None, "week 6");
    }

    /// Four-byte counts overflow a 32-bit system's sizes: 0x3333_3334 transitions of 5 bytes
    /// each wrap to 4.
    #[test]
    fn counts_past_the_address_space_are_refused() {
        for version in [0, b'2'] {
            for at in 0..6 {
                let mut b = b"TZif".to_vec();
                b.push(version);
                b.resize(44, 0);
                b[20 + at * 4..24 + at * 4].copy_from_slice(&0x3333_3334u32.to_be_bytes());
                b.resize(200, 0);
                assert!(LocalZone::from_tzif("bad", &b).is_err(), "version {version}, count {at}");
            }
        }
    }

    #[test]
    fn system_zone_files_agree_with_their_rules() {
        for name in ["Europe/Amsterdam", "America/New_York", "Australia/Sydney", "Asia/Kolkata", "UTC"] {
            let Ok(bytes) = std::fs::read(format!("/usr/share/zoneinfo/{name}")) else { continue };
            let z = LocalZone::from_tzif(name, &bytes).unwrap_or_else(|e| panic!("this machine's {name}: {e}"));
            if name == "Europe/Amsterdam" {
                assert_eq!(z.offset_at(1_730_973_600), 3600, "November 2024");
                assert_eq!(z.offset_at(1_720_684_800), 7200, "July 2024");
                assert_eq!(z.offset_at(4_102_444_800 + 180 * 86_400), 7200, "summer 2100, from the footer rule");
            }
        }
    }
}
