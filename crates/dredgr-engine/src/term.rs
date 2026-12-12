//! The term filter Prowlarr runs after some searches (`IndexerBase.FilterReleasesByQuery`, its
//! rule read from Prowlarr's source): on the releases of the native trackers that filter by the
//! term (BeyondHD, FileList, IPTorrents) and of every definition with an `andmatch` row filter
//! (observed, `cargo xt compare`, `dredgrprobeandmatch*`).

use crate::search::Query;

/// Every run of characters that are not word characters a space, trimmed (.NET's
/// `Regex.Replace(term, "[\W]+", " ").Trim()`, observed HDBits `movie-q-special`).
pub fn non_words(text: &str) -> String {
    static RUNS: std::sync::OnceLock<crate::regex::Regex> = std::sync::OnceLock::new();
    let runs = RUNS.get_or_init(|| crate::regex::Regex::new(r"[^\w]+").expect("the pattern compiles"));
    let space = crate::regex::Replacement::new(" ", runs);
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
        let words = non_words(term)
            .split(' ')
            .filter(|w| w.encode_utf16().count() > 1 && !COMMON.iter().any(|c| c.eq_ignore_ascii_case(w)))
            .map(str::to_lowercase)
            .collect();
        Some(Words(words))
    }

    /// Whether a release with these texts is kept: the words held in any of them, counted
    /// together (SpeedApp's title and description: a title holding one word of two and a
    /// description the other is kept, observed `native/speedapp.json` `filter`).
    pub fn kept_in(&self, texts: &[&str]) -> bool {
        let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
        let held = self.0.iter().filter(|w| texts.iter().any(|t| t.contains(w.as_str()))).count();
        held >= if self.0.len() > 1 { 2 } else { 1 }
    }

    pub fn kept(&self, title: &str) -> bool {
        let title = title.to_lowercase();
        let held = self.0.iter().filter(|w| title.contains(w.as_str())).count();
        held >= if self.0.len() > 1 { 2 } else { 1 }
    }
}
