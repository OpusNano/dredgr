//! The `diacritics` filter as Prowlarr runs it (D-278, observed with `cargo xt compare`, probe
//! `dredgrprobediacritics`): the text in canonical decomposition (NFD), every non-spacing mark
//! (Mn) of the BMP removed, then canonical composition (NFC), at Unicode 15.0. Spacing marks (the
//! vowel signs of Indic scripts), enclosing marks and marks outside the BMP stay: .NET reads UTF-16
//! units, and a surrogate is no mark. `й` becomes `и`, `ё` `е`; `Đ`, `Ø`, `ł` have no decomposition
//! and stay.
//!
//! The NFD of a text with the marks removed equals the marks removed from each character's full
//! decomposition, put in canonical order once at the end (a stable sort by class, which removing
//! elements does not disturb). So the table holds each decomposition with the marks already gone
//! (`table.rs`, from `tools/gen_diacritics.pl`), the classes of what is left that are not 0, and
//! only the compositions whose two parts can be left; Hangul is computed.

mod table;

use table::{CLASSES, COMPOSED, DECOMPOSED, DECOMPOSED_KEYS, DECOMPOSED_MULTI, REMOVED};

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// A multi-character decomposition's index in `DECOMPOSED_MULTI`.
const MULTI: u32 = 0x8000_0000;

/// Whether the filter removes `c` (a non-spacing mark of the BMP).
fn removed(c: u32) -> bool {
    if !(0x300..=0xFFFF).contains(&c) {
        return false;
    }
    let c = c as u16;
    let i = REMOVED.partition_point(|&(_, last)| last < c);
    REMOVED.get(i).is_some_and(|&(first, _)| first <= c)
}

/// The canonical combining class of `c`, which the filter keeps.
fn class(c: u32) -> u8 {
    if c < 0x300 {
        return 0;
    }
    let i = CLASSES.partition_point(|&(_, last, _)| last < c);
    CLASSES.get(i).filter(|&&(first, _, _)| first <= c).map_or(0, |&(_, _, k)| k)
}

/// Appends `c`'s full canonical decomposition, its non-spacing BMP marks removed.
fn push_decomposed(c: char, out: &mut Vec<u32>) {
    let c = c as u32;
    if (S_BASE..S_BASE + S_COUNT).contains(&c) {
        let s = c - S_BASE;
        out.push(L_BASE + s / N_COUNT);
        out.push(V_BASE + s % N_COUNT / T_COUNT);
        if !s.is_multiple_of(T_COUNT) {
            out.push(T_BASE + s % T_COUNT);
        }
        return;
    }
    if c >= 0xC0
        && let Ok(i) = DECOMPOSED_KEYS.binary_search(&c)
    {
        let v = DECOMPOSED[i];
        if v & MULTI != 0 {
            out.extend(DECOMPOSED_MULTI[(v & !MULTI) as usize..].iter().take_while(|&&p| p != 0));
        } else if v != 0 {
            out.push(v);
        }
    } else if !removed(c) {
        out.push(c);
    }
}

/// The primary composite of `first` and `second` that can be left after the filter.
fn compose(first: u32, second: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&first) && (V_BASE..V_BASE + V_COUNT).contains(&second) {
        return Some(S_BASE + ((first - L_BASE) * V_COUNT + (second - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&first)
        && (first - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&second)
    {
        return Some(first + second - T_BASE);
    }
    COMPOSED.binary_search_by(|&(a, b, _)| (a, b).cmp(&(first, second))).ok().map(|i| COMPOSED[i].2)
}

/// Prowlarr's `diacritics`: NFD, the BMP's non-spacing marks removed, NFC (Unicode 15.0).
pub(super) fn remove(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    let mut chars: Vec<u32> = Vec::with_capacity(text.len());
    for c in text.chars() {
        push_decomposed(c, &mut chars);
    }
    // Canonical order: each run of characters with a class other than 0 sorted by class, stably.
    let mut i = 0;
    while i < chars.len() {
        if class(chars[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && class(chars[i]) != 0 {
            i += 1;
        }
        chars[start..i].sort_by_key(|&c| class(c));
    }
    // Canonical composition: a character joins the last starter unless something between them is
    // a starter or has a class as high as its own.
    let mut out: Vec<u32> = Vec::with_capacity(chars.len());
    let mut starter: Option<usize> = None;
    let mut last_class = 0u8;
    for c in chars {
        let k = class(c);
        if let Some(s) = starter {
            let adjacent = out.len() == s + 1;
            if (adjacent || (last_class != 0 && last_class < k))
                && let Some(composite) = compose(out[s], c)
            {
                out[s] = composite;
                continue;
            }
        }
        if k == 0 {
            starter = Some(out.len());
        }
        last_class = k;
        out.push(c);
    }
    out.into_iter().filter_map(char::from_u32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_normalization::UnicodeNormalization;

    /// The rule written with a full normaliser (of a later Unicode version, so only on text Unicode
    /// 15.0 assigns) and the non-spacing marks from the regular expression tables.
    fn reference(text: &str, mn: &regex_syntax::hir::ClassUnicode) -> String {
        let ranges = mn.ranges();
        let is_mn = |c: char| {
            let i = ranges.partition_point(|r| r.end() < c);
            ranges.get(i).is_some_and(|r| r.start() <= c)
        };
        text.nfd().filter(|&c| !(c as u32 <= 0xFFFF && is_mn(c))).nfc().collect()
    }

    fn mn() -> regex_syntax::hir::ClassUnicode {
        match regex_syntax::parse(r"\p{Mn}").expect("Mn").into_kind() {
            regex_syntax::hir::HirKind::Class(regex_syntax::hir::Class::Unicode(c)) => c,
            other => panic!("{other:?}"),
        }
    }

    fn assigned() -> impl Iterator<Item = char> {
        table::ASSIGNED.iter().flat_map(|&(a, b)| (a..=b).filter_map(char::from_u32))
    }

    /// What Prowlarr 2.7 answered for the probe's texts (golden
    /// `search/dredgrprobediacritics-rss.json`, D-278).
    #[test]
    fn as_prowlarr_removes_them() {
        for (text, want) in [
            ("Ёлка йод ЙЁ", "Елка иод ИЕ"),
            ("Café ŠĐČŽšđčćž Đorđe Øresund Łódź straße", "Cafe SĐCZsđccz Đorđe Øresund Łodz straße"),
            ("ﬁ ² ｶﾞ", "ﬁ ² ｶﾞ"),
            ("Tiếng Việt", "Tieng Viet"),
            ("हिन्दी क़", "हिनदी क"),
            ("বাংলা ো \u{09C7}\u{09BE}", "বাংলা ো ো"),
            ("a\u{20DD} ❤\u{FE0F}", "a\u{20DD} ❤"),
            ("a\u{1D167}b \u{11001}x \u{E0100}y", "a\u{1D167}b \u{11001}x \u{E0100}y"),
            ("\u{1100}\u{1161}\u{11A8} \u{AC00}\u{11A8}", "각 각"),
            ("e\u{0301} \u{0301}abc A\u{030A}\u{0301}", "e abc A"),
            ("\u{0344} \u{0F73} \u{212B} \u{F900}", "  A 豈"),
            ("ガ パ が", "カ ハ か"),
            ("\u{1D15E}", "\u{1D157}\u{1D165}"),
            // Unicode 15.0's tables: U+0ECE (15.0) is removed, U+0897 (16.0) is not a mark yet.
            ("\u{0897}a \u{0ECE}a \u{0CF3}b", "\u{0897}a a \u{0CF3}b"),
            // A removed mark between the parts no longer blocks their composition.
            ("\u{09C7}\u{0981}\u{09BE} \u{1100}\u{0301}\u{1161} \u{AC00}\u{0301}\u{11A8}", "ো 가 각"),
        ] {
            assert_eq!(remove(text), want, "{text:?}");
        }
    }

    #[test]
    fn every_character_alone_and_after_a_letter_as_the_rule() {
        let mn = mn();
        for c in assigned() {
            for text in [c.to_string(), format!("é{c}"), format!("{c}\u{0301}"), format!("a{c}b")] {
                assert_eq!(remove(&text), reference(&text, &mn), "U+{:04X} in {text:?}", c as u32);
            }
        }
    }

    /// Marks and the parts of compositions in every order, so that canonical order and blocking
    /// are exercised, also with removed marks of class 0 between kept ones.
    #[test]
    fn mixed_sequences_as_the_rule() {
        let mn = mn();
        let mut pool: Vec<char> = "aeoAkKᄀ각가\u{1161}\u{11A8}\u{09C7}\u{09BE}\u{0981}\u{0B47}\u{0B3E}\u{0301}\u{0327}\u{0323}\u{0308}\u{302E}\u{1D165}\u{1D16E}\u{1D167}\u{110BA}\u{11099}\u{0F72}\u{0F71}\u{1B05}\u{1B35}\u{1B34}\u{0BC6}\u{0BBE}\u{0BD7}\u{0B92}"
            .chars()
            .collect();
        pool.extend(COMPOSED.iter().flat_map(|&(a, b, _)| [a, b]).filter_map(char::from_u32));
        // A fixed linear congruential sequence: reproducible, no dependency.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..200_000 {
            let mut text = String::new();
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let len = 1 + (seed >> 60) as usize;
            for _ in 0..len {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                text.push(pool[(seed >> 33) as usize % pool.len()]);
            }
            assert_eq!(remove(&text), reference(&text, &mn), "{text:?} {:X?}", text.chars().map(|c| c as u32).collect::<Vec<_>>());
        }
    }

    /// The table is what the generator writes (it needs Perl's Unicode 15.0 data; skipped, with a
    /// note, where Perl has another version).
    #[test]
    fn the_table_is_generated() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = match std::process::Command::new("perl").arg(root.join("tools/gen_diacritics.pl")).output() {
            Ok(out) if out.status.success() => out.stdout,
            Ok(out) => return eprintln!("gen_diacritics.pl: {}", String::from_utf8_lossy(&out.stderr)),
            Err(e) => return eprintln!("perl: {e}"),
        };
        let committed = std::fs::read(root.join("crates/dredgr-engine/src/filter/diacritics/table.rs")).expect("table");
        assert!(out == committed, "table.rs differs from tools/gen_diacritics.pl's output: regenerate it");
    }
}
