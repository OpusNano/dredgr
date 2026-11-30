//! The host's time zone, read from the system's TZif data (`TZ`, else `/etc/localtime`).
//!
//! Prowlarr reads zone-less dates and writes `pubDate` in its host's zone (observed), so dredgr
//! needs the same zone, with its daylight-saving rules, for every instant. The zone database
//! format is RFC 8536: transition times, then a POSIX `TZ` rule for instants after the last one.
//! A zone that cannot be read is UTC, and the server says so at start.

use dredgr_engine::date::{self, Zone};

/// A time zone from a TZif file or a POSIX `TZ` rule.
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
            n if n == self.transitions.len() => self.rule.as_ref().map_or(self.transitions[n - 1].1, |r| r.offset_at(utc)),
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

    /// The host's zone: `TZ` (a zone name, a file path or a POSIX rule), else `/etc/localtime`.
    pub fn from_host() -> Result<LocalZone, String> {
        match std::env::var("TZ") {
            Ok(tz) if !tz.is_empty() => {
                let tz = tz.strip_prefix(':').unwrap_or(&tz);
                let path = if tz.starts_with('/') { tz.to_string() } else { format!("/usr/share/zoneinfo/{tz}") };
                match std::fs::read(&path) {
                    Ok(bytes) => LocalZone::from_tzif(tz, &bytes),
                    Err(_) => {
                        let rule = Rule::parse(tz).ok_or_else(|| format!("TZ={tz}: neither a zone file nor a POSIX rule"))?;
                        Ok(LocalZone { name: tz.to_string(), transitions: Vec::new(), initial: rule.std, rule: Some(rule) })
                    }
                }
            }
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
        // counts overflow a 32-bit system's sizes (V13-a2): a corrupt file is refused there too.
        let len = |[isut, isstd, leap, time, typ, chars]: [usize; 6], tsize: usize| -> Option<usize> {
            let parts = [time.checked_mul(tsize + 1)?, typ.checked_mul(6)?, chars, leap.checked_mul(tsize + 4)?, isstd, isut];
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
        let initial = (0..typ).map(utoff).find(|t| t.as_ref().is_ok_and(|(_, dst)| !dst)).unwrap_or_else(|| utoff(0))?.0;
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

    /// A corrupt file's counts are refused, not multiplied past `usize` (V13-a2): four-byte
    /// counts overflow a 32-bit system's sizes, where 0x3333_3334 transitions of 5 bytes each
    /// wrapped to 4 and the reader sliced past the data (a panic at start) instead of refusing.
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
        // Read whatever zone files this machine has; each must parse.
        for name in ["Europe/Amsterdam", "America/New_York", "Australia/Sydney", "Asia/Kolkata", "UTC"] {
            let Ok(bytes) = std::fs::read(format!("/usr/share/zoneinfo/{name}")) else { continue };
            let z = LocalZone::from_tzif(name, &bytes).unwrap_or_else(|e| panic!("{e}"));
            if name == "Europe/Amsterdam" {
                assert_eq!(z.offset_at(1_730_973_600), 3600, "November 2024");
                assert_eq!(z.offset_at(1_720_684_800), 7200, "July 2024");
                assert_eq!(z.offset_at(4_102_444_800 + 180 * 86_400), 7200, "summer 2100, from the footer rule");
            }
        }
    }
}
