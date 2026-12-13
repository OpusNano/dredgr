//! How Prowlarr reads a search's term and ids and a site's numbers and dates for its native
//! trackers, as observed through AvistaZ (golden `native/avistaz.json`, groups `terms-a`,
//! `terms-b`, `dates`, `rows`). Shared by every native tracker.

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::search::{Query, SearchType};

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

/// The query's words cleaned, a TV search's episode added (`S01E02`, as
/// [`crate::avistaz::episode_term`] writes it), trimmed.
pub(crate) fn with_episode(q: &Query) -> String {
    let words = sanitized(q.q.as_deref().unwrap_or(""));
    match q.kind {
        SearchType::Tv => format!("{words} {}", crate::avistaz::episode_term(q, false)).trim().to_string(),
        _ => words.trim().to_string(),
    }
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
