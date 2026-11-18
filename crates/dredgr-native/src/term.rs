//! How Prowlarr reads a search's term and ids and a site's numbers and dates for its native
//! trackers, as observed through AvistaZ (golden `native/avistaz.json`, groups `terms-a`,
//! `terms-b`, `dates`, `rows`; NT-a2, D-236). Shared by every native tracker.

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::search::Query;

/// The search term as Prowlarr sends it to a native tracker (observed, `terms-a`, `terms-c`,
/// `modes-cats`): `` ` `` and `’` become `'`, `–` becomes `-`; then word characters and spaces as
/// .NET has them (letters, digits and marks of every script; a tab, a no-break space) and
/// `%'()-./@[]_+` stay, every other character goes (`!#$&*,:;<=>?\^{|}~"`, `…«»¿¡·©€§°×†`,
/// controls). Not trimmed: the tracker's request trims what it sends.
pub fn sanitized(q: &str) -> String {
    static DROP: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let drop = DROP.get_or_init(|| dredgr_engine::regex::Regex::new(r"[^\w\s%'()\-./@\[\]+]").expect("the term's pattern compiles"));
    let mapped: String = q.chars().map(|c| match c {
        '`' | '’' => '\'',
        '–' => '-',
        c => c,
    }).collect();
    let none = dredgr_engine::regex::Replacement::new("", drop);
    // The pattern is a character class: it cannot give up on any input.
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

/// Every run of characters that are not word characters a space, trimmed (.NET's
/// `Regex.Replace(term, "[\W]+", " ").Trim()`, observed HDBits `movie-q-special`).
pub(crate) fn non_words(text: &str) -> String {
    static RUNS: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let runs = RUNS.get_or_init(|| dredgr_engine::regex::Regex::new(r"[^\w]+").expect("the pattern compiles"));
    let space = dredgr_engine::regex::Replacement::new(" ", runs);
    // A character class: it cannot give up on any input.
    runs.replace_all(text, &space).map_or_else(|_| text.to_string(), |c| c.into_owned()).trim().to_string()
}

/// The words of a search's term a release's title must hold, for the trackers whose releases
/// Prowlarr filters by the term (`IndexerBase.FilterReleasesByQuery`, read for its rule; observed
/// BeyondHD `filter-*`, `modes-*`): the term's runs of word characters of two characters or more
/// (.NET's length), without `and`, `the`, `an`, `of` in any case; a release is kept when its
/// title holds, in any case, one of them where there is one, two of them where there are more
/// (none where there are none: every release goes, `short`, `all-common`). A search with no term
/// or with an id keeps every release (`movie-imdb`, `tv-imdb`, `tv-daily-blank`); a season or an
/// episode is no id (`tv-season`, `tv-ep`). Case is compared by lowercasing (`accent-case`); `ß`
/// is not `ss` (`sharp-s`).
#[derive(Debug)]
pub struct Words(Vec<String>);

const COMMON: &[&str] = &["and", "the", "an", "of"];

impl Words {
    pub fn of(q: &Query) -> Option<Words> {
        let term = q.q.as_deref().filter(|t| !t.trim().is_empty())?;
        let ids = [&q.imdbid, &q.tmdbid, &q.tvdbid, &q.rid, &q.tvmazeid, &q.traktid, &q.doubanid];
        if ids.iter().any(|v| v.as_deref().is_some_and(|v| !v.trim().is_empty())) {
            return None;
        }
        let words = non_words(term).split(' ').filter(|w| w.encode_utf16().count() > 1 && !COMMON.iter().any(|c| c.eq_ignore_ascii_case(w))).map(str::to_lowercase).collect();
        Some(Words(words))
    }

    /// Whether a release of this title is kept.
    pub fn kept(&self, title: &str) -> bool {
        let title = title.to_lowercase();
        let held = self.0.iter().filter(|w| title.contains(w.as_str())).count();
        held >= if self.0.len() > 1 { 2 } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The terms Prowlarr was sent (golden `native/avistaz.json`), as the request has them before
    /// the trim.
    #[test]
    fn terms_are_cleaned_as_prowlarrs() {
        assert_eq!(sanitized("a!b#c$d%e'f(g)h*i,j-k.l/m:n;o<p=q>r?s@t[u\\v]w^x_y`z{1|2}3~4"), "abcd%e'f(g)hij-k.l/mnopqrs@t[uv]wx_y'z1234");
        assert_eq!(sanitized("Café & co +1 \"quoted\""), "Café  co +1 quoted");
        assert_eq!(sanitized("Ünïcödé 日本語 ٣５ ß"), "Ünïcödé 日本語 ٣５ ß");
        assert_eq!(sanitized("a’b–c…d«e»f¿g¡h·i©j€k§l°m×n†o"), "a'b-cdefghijklmno");
        assert_eq!(sanitized("a\tb\u{7f}c\u{a0}d"), "a\tbc\u{a0}d");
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

    /// The term filter (observed BeyondHD `filter-a`, `filter-b`, `filter-c`).
    #[test]
    fn titles_are_kept_by_the_terms_words() {
        let kept = |q: Query, title: &str| Words::of(&q).is_none_or(|w| w.kept(title));
        let s = |t: &str| Query { q: Some(t.into()), ..Query::default() };
        assert!(kept(s("film"), "Some FILM 2019"));
        assert!(kept(s("the FILM"), "Some Film"));
        assert!(kept(s("Some Film 2019 GRP"), "Some Film 2160p"));
        assert!(!kept(s("Some Film 2019 GRP"), "Half Film 2020"));
        assert!(!kept(s("a b"), "a b"));
        assert!(!kept(s("AND of"), "and of"));
        assert!(kept(s("x_y"), "Zero x_y"));
        assert!(kept(s("Film-2019"), "Some Film 2019"));
        assert!(kept(s("CAFÉ"), "Café & co"));
        assert!(!kept(s("straße"), "Strasse Film"));
        assert!(kept(Query { imdbid: Some("tt1".into()), ..s("zzz") }, "x"));
        assert!(!kept(Query { season: Some("1".into()), ep: Some("2".into()), ..s("zzz") }, "x"));
        assert!(kept(s("  "), "x"));
    }
}
