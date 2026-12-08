//! How Prowlarr reads a search's term and ids and a site's numbers and dates for its native
//! trackers, as observed through AvistaZ (golden `native/avistaz.json`, groups `terms-a`,
//! `terms-b`, `dates`, `rows`). Shared by every native tracker.

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::search::Query;

/// The search term as Prowlarr sends it to a native tracker (observed, `terms-a`, `terms-c`,
/// `modes-cats`; Anidub's `q-dashes`): its standard dashes and quotes first
/// (`SearchCriteriaBase`: a run of dashes, `\p{Pd}+`, is one `-`, so `Re—Zero` is `Re-Zero`;
/// `` ` `` `´` `‘` `’` are `'`); then word characters and spaces as
/// .NET has them (letters, digits and marks of every script; a tab, a no-break space) and
/// `%'()-./@[]_+` stay, every other character goes (`!#$&*,:;<=>?\^{|}~"`, `…«»¿¡·©€§°×†`,
/// controls). Not trimmed: the tracker's request trims what it sends.
pub fn sanitized(q: &str) -> String {
    static DROP: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    static DASHES: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let drop = DROP.get_or_init(|| {
        dredgr_engine::regex::Regex::new(r"[^\w\s%'()\-./@\[\]+]").expect("the term's pattern compiles")
    });
    let dashes =
        DASHES.get_or_init(|| dredgr_engine::regex::Regex::new(r"\p{Pd}+").expect("the dashes' pattern compiles"));
    let one = dredgr_engine::regex::Replacement::new("-", dashes);
    // Both patterns are character classes: they cannot give up on any input.
    let q = dashes.replace_all(q, &one).map_or_else(|_| q.to_string(), |c| c.into_owned());
    let mapped: String = q
        .chars()
        .map(|c| match c {
            '`' | '\u{b4}' | '\u{2018}' | '’' => '\'',
            c => c,
        })
        .collect();
    let none = dredgr_engine::regex::Replacement::new("", drop);
    drop.replace_all(&mapped, &none).map_or(mapped.clone(), |c| c.into_owned())
}

/// A whole number as Prowlarr coerces an id (`12x` is 12): read as a site's numbers are
/// ([`dredgr_engine::release::parse_decimal`]: digits and separators kept, the rest dropped),
/// kept when it is whole, above 0 and within a 32-bit integer.
pub fn number(text: Option<&str>) -> Option<u64> {
    let v = dredgr_engine::release::parse_decimal(text?).ok()??;
    (v.fract() == 0.0 && v > 0.0 && v <= f64::from(i32::MAX)).then_some(v as u64)
}

/// An IMDb id's number, with or without `tt` (`tt0111161`, `1234567`).
pub fn imdb_number(text: &str) -> Option<u64> {
    let t = text.trim();
    let digits = t.strip_prefix("tt").or_else(|| t.strip_prefix("TT")).unwrap_or(t);
    number(Some(digits))
}

/// The query's IMDb id as a tracker is sent it: `tt` and at least seven digits.
pub fn imdb(q: &Query) -> Option<String> {
    q.imdbid.as_deref().and_then(imdb_number).map(|n| format!("tt{n:07}"))
}

/// A site's date as .NET's `DateTime.Parse` reads it (invariant culture, to universal time): an
/// offset honoured, a date without one read in local time.
pub fn date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    dredgr_engine::date::parse_loose(text, clock).ok()
}

pub(crate) use dredgr_engine::term::{Words, non_words};

#[cfg(test)]
mod tests {
    use super::*;

    /// The terms Prowlarr was sent (golden `native/avistaz.json`), as the request has them before
    /// the trim.
    #[test]
    fn terms_are_cleaned_as_prowlarrs() {
        assert_eq!(
            sanitized("a!b#c$d%e'f(g)h*i,j-k.l/m:n;o<p=q>r?s@t[u\\v]w^x_y`z{1|2}3~4"),
            "abcd%e'f(g)hij-k.l/mnopqrs@t[uv]wx_y'z1234"
        );
        assert_eq!(sanitized("Café & co +1 \"quoted\""), "Café  co +1 quoted");
        assert_eq!(sanitized("Ünïcödé 日本語 ٣５ ß"), "Ünïcödé 日本語 ٣５ ß");
        assert_eq!(sanitized("a’b–c…d«e»f¿g¡h·i©j€k§l°m×n†o"), "a'b-cdefghijklmno");
        assert_eq!(sanitized("a\tb\u{7f}c\u{a0}d"), "a\tbc\u{a0}d");
        // Prowlarr's standard dashes and quotes (Anidub's `q-dashes`).
        assert_eq!(sanitized("Re—Zero a--b c‐–―d"), "Re-Zero a-b c-d");
        assert_eq!(sanitized("a´b‘c"), "a'b'c");
    }

    #[test]
    fn ids_are_coerced() {
        assert_eq!(number(Some("278")), Some(278));
        assert_eq!(number(Some("12x")), Some(12));
        assert_eq!(number(Some("abc")), None);
        assert_eq!(number(Some("")), None);
        assert_eq!(number(Some("0")), None);
        assert_eq!(imdb_number("tt12345678"), Some(12_345_678));
        assert_eq!(imdb_number("1234567"), Some(1_234_567));
        let q = Query { imdbid: Some("0111161".into()), ..Query::default() };
        assert_eq!(imdb(&q).as_deref(), Some("tt0111161"));
    }
}
