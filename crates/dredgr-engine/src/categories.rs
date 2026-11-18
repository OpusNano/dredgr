//! Categories: the standard Newznab table, and the mapping between a definition's tracker
//! categories and standard ones in both directions.
//!
//! The *arr apps store category ids, so these must come out exactly as Prowlarr's do. What is
//! known so far (`docs/research/prowlarr-observed.md`): a tracker category with a description is
//! also offered as a custom category, whose id is 100000 plus the tracker's id when that is a
//! number, and 100000 plus a 16-bit hash of the id otherwise ([`custom_id`]). The rest is this
//! module's reading of the format reference and is marked **Probe** (`docs/VERIFICATION.md` 2.3).

use crate::definition::Caps;

/// The standard categories every definition maps onto (the format reference's table).
pub const STANDARD: &[(u32, &str)] = &[
    (1000, "Console"),
    (1010, "Console/NDS"),
    (1020, "Console/PSP"),
    (1030, "Console/Wii"),
    (1040, "Console/XBox"),
    (1050, "Console/XBox 360"),
    (1060, "Console/Wiiware"),
    (1070, "Console/XBox 360 DLC"),
    (1080, "Console/PS3"),
    (1090, "Console/Other"),
    (1110, "Console/3DS"),
    (1120, "Console/PS Vita"),
    (1130, "Console/WiiU"),
    (1140, "Console/XBox One"),
    (1180, "Console/PS4"),
    (2000, "Movies"),
    (2010, "Movies/Foreign"),
    (2020, "Movies/Other"),
    (2030, "Movies/SD"),
    (2040, "Movies/HD"),
    (2045, "Movies/UHD"),
    (2050, "Movies/BluRay"),
    (2060, "Movies/3D"),
    (2070, "Movies/DVD"),
    (2080, "Movies/WEB-DL"),
    // Prowlarr's, as 5090 below.
    (2090, "Movies/x265"),
    (3000, "Audio"),
    (3010, "Audio/MP3"),
    (3020, "Audio/Video"),
    (3030, "Audio/Audiobook"),
    (3040, "Audio/Lossless"),
    (3050, "Audio/Other"),
    (3060, "Audio/Foreign"),
    (4000, "PC"),
    (4010, "PC/0day"),
    (4020, "PC/ISO"),
    (4030, "PC/Mac"),
    (4040, "PC/Mobile-Other"),
    (4050, "PC/Games"),
    (4060, "PC/Mobile-iOS"),
    (4070, "PC/Mobile-Android"),
    (5000, "TV"),
    (5010, "TV/WEB-DL"),
    (5020, "TV/Foreign"),
    (5030, "TV/SD"),
    (5040, "TV/HD"),
    (5045, "TV/UHD"),
    (5050, "TV/Other"),
    (5060, "TV/Sport"),
    (5070, "TV/Anime"),
    (5080, "TV/Documentary"),
    // Prowlarr's, though not in the definitions' schema (observed: TorrentDay's caps, NT-i; the
    // caps of indexer 0, `test/id0.json`).
    (5090, "TV/x265"),
    (6000, "XXX"),
    (6010, "XXX/DVD"),
    (6020, "XXX/WMV"),
    (6030, "XXX/XviD"),
    (6040, "XXX/x264"),
    (6045, "XXX/UHD"),
    (6050, "XXX/Pack"),
    (6060, "XXX/ImageSet"),
    (6070, "XXX/Other"),
    (6080, "XXX/SD"),
    (6090, "XXX/WEB-DL"),
    (7000, "Books"),
    (7010, "Books/Mags"),
    (7020, "Books/EBook"),
    (7030, "Books/Comics"),
    (7040, "Books/Technical"),
    (7050, "Books/Other"),
    (7060, "Books/Foreign"),
    (8000, "Other"),
    (8010, "Other/Misc"),
    (8020, "Other/Hashed"),
];

/// Custom category ids start here: tracker category `n` is offered as `100000 + n`.
pub const CUSTOM_BASE: u32 = 100_000;

/// The custom category offered for a tracker category id: `100000 + n` for a number `n`
/// (`007` is 7), otherwise `100000` plus the first two bytes of the SHA-1 of the id's UTF-8
/// text, read little-endian. Inferred from eleven ids in Prowlarr 2.7.0's caps (2026-11-11,
/// `dredgrfeedfull`: `x` 162993, `Other` 127246, `other` 138096, `1a` 111419, ...), all matched
/// by this rule; no Prowlarr source was read. **Probe**: negative and very large numbers.
pub fn custom_id(tracker: &str) -> u32 {
    match tracker.parse::<u32>() {
        Ok(n) => CUSTOM_BASE.saturating_add(n),
        Err(_) => {
            let h = crate::sha1::sha1(tracker.as_bytes());
            CUSTOM_BASE + u32::from(u16::from_le_bytes([h[0], h[1]]))
        }
    }
}

/// The standard id for a category name as definitions write it (`Movies/HD`).
pub fn standard_id(name: &str) -> Option<u32> {
    STANDARD.iter().find(|(_, n)| *n == name).map(|(id, _)| *id)
}

/// The parent of a standard category (`2040` to `2000`); a top-level id is its own parent.
pub fn parent(id: u32) -> u32 {
    id - id % 1000
}

/// Whether a release with these categories belongs in the answer to a search for `requested`:
/// it has a category and, if the client asked for some, one of them or a child of one (observed
/// for definitions, Generic sites and native trackers).
pub fn wanted(categories: &[u32], requested: &[u32]) -> bool {
    !categories.is_empty() && (requested.is_empty() || categories.iter().any(|&c| requested.contains(&c) || (c < CUSTOM_BASE && requested.contains(&parent(c)))))
}

/// One tracker category and what it maps to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    /// The tracker's id, as written.
    pub tracker: String,
    /// The standard category.
    pub standard: u32,
    /// The custom category offered for it, if any.
    pub custom: Option<u32>,
    pub desc: Option<String>,
    pub default: bool,
}

/// A definition's category mappings, in the order written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategoryMap {
    pub mappings: Vec<Mapping>,
}

impl CategoryMap {
    /// Build the map from a definition's caps. Names that are not standard categories are skipped
    /// here; the loader reports them.
    pub fn new(caps: &Caps) -> CategoryMap {
        let mut mappings = Vec::new();
        for (tracker, name) in &caps.categories {
            if let Some(standard) = standard_id(name) {
                mappings.push(Mapping { tracker: tracker.clone(), standard, custom: None, desc: None, default: false });
            }
        }
        for m in &caps.category_mappings {
            let Some(standard) = standard_id(&m.cat) else { continue };
            // Observed: a mapping with a description gets a custom category, one without does
            // not (`Movies/HD` without `desc` in `dredgrprobejson`).
            let custom = m.desc.as_ref().map(|_| custom_id(&m.id));
            mappings.push(Mapping { tracker: m.id.clone(), standard, custom, desc: m.desc.clone(), default: m.default });
        }
        CategoryMap { mappings }
    }

    /// The tracker categories for the categories a client asked for (`.Categories`). With none
    /// asked for, the mappings marked `default`.
    ///
    /// **Probe**: whether asking for a parent (2000) selects mappings to its children (2040)
    /// (assumed yes), whether asking for a child selects a mapping to its parent (assumed no),
    /// and the order (assumed: the order of the mappings, each tracker id once).
    pub fn tracker_categories(&self, requested: &[u32]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |id: &str| {
            if !out.iter().any(|o| o == id) {
                out.push(id.to_string());
            }
        };
        if requested.is_empty() {
            for m in self.mappings.iter().filter(|m| m.default) {
                push(&m.tracker);
            }
            return out;
        }
        for m in &self.mappings {
            let wanted = requested.iter().any(|&r| {
                Some(r) == m.custom || r == m.standard || (r % 1000 == 0 && r < CUSTOM_BASE && parent(m.standard) == r)
            });
            if wanted {
                push(&m.tracker);
            }
        }
        out
    }

    /// The categories a release in tracker category `tracker` is reported with: for every mapping
    /// of it in order, its standard category, then its custom one, each once (observed, D-106:
    /// seedpool-api's id 6, mapped to TV/Anime and Movies/Other with one description, gave 5070,
    /// 100006, 2020). **Probe**: whether parents are added (assumed not).
    pub fn release_categories(&self, tracker: &str) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        self.add_release_categories(tracker, &mut out, 0);
        out
    }

    /// [`CategoryMap::release_categories`] appended to `out`, skipping ids `out` already holds
    /// (the same list as appending each id of `release_categories` that is not there yet,
    /// without building it first).
    ///
    /// `out[from..]` is the release's list so far (the list before `from` belongs to other
    /// releases, D-077); an id already in it is not added again.
    ///
    /// The tracker category is matched without regard to case (observed 2026-11-14, `cargo xtask
    /// compare`, `dredgrprobefilter`: `other` and `OTHER` both found the mapping `Other`, as
    /// torrentby's `text: other` does), letters outside ASCII too (`ärger` and `ÄRGER` found
    /// `Ärger`; D-110).
    pub fn add_release_categories(&self, tracker: &str, out: &mut Vec<u32>, from: usize) {
        for m in self.mappings.iter().filter(|m| eq_ignore_case(&m.tracker, tracker)) {
            if !out[from..].contains(&m.standard) {
                out.push(m.standard);
            }
            if let Some(c) = m.custom
                && !out[from..].contains(&c)
            {
                out.push(c);
            }
        }
    }

    /// The categories of a native tracker's release whose site category is named `desc`: every
    /// mapping of that name (without regard to case, as [`Self::add_desc_categories`]), its
    /// standard category then its custom one, repeats kept, as Prowlarr writes them for its own
    /// trackers (observed FileList `rows`: `RO Dubbed`, mapped to 2010 and 5020, gave 2010,
    /// 100028, 5020, 100028).
    pub fn desc_categories_repeated(&self, desc: &str, out: &mut Vec<u32>) {
        for m in self.mappings.iter().filter(|m| m.desc.as_deref().is_some_and(|d| eq_ignore_case(d, desc))) {
            out.push(m.standard);
            out.extend(m.custom);
        }
    }

    /// The categories of a release whose `categorydesc` is `desc`: of the mapping (or mappings)
    /// with that description only, its standard category then its custom one, not every mapping
    /// of the same tracker id (observed 2026-11-14, `cargo xtask corpus`, L3: nethd's `Movie` and
    /// `TV` both map id 401; `Movie` gave 2000, 100401 and `TV` 5000, 100401). The description
    /// is matched without regard to case, as the id is (observed 2026-11-14, `cargo xtask
    /// compare`, `dredgrprobefilter`: `séries hd`, `SéRIES HD` and `SÉRIES HD` all found
    /// `Séries HD`; D-110).
    pub fn add_desc_categories(&self, desc: &str, out: &mut Vec<u32>, from: usize) {
        for m in self.mappings.iter().filter(|m| m.desc.as_deref().is_some_and(|d| eq_ignore_case(d, desc))) {
            if !out[from..].contains(&m.standard) {
                out.push(m.standard);
            }
            if let Some(c) = m.custom
                && !out[from..].contains(&c)
            {
                out.push(c);
            }
        }
    }
}

/// Whether two names are equal without regard to case, one character against one by their
/// simple lower-case forms, `İ` (U+0130) kept as it is (.NET's invariant `ToLower`). Observed
/// (D-110, D-280, `dredgrprobefilter`): `ärger` and `ÄRGER` found `Ärger`, `straße` and `STRAẞE`
/// found `Straße`, the Kelvin sign `\u{212a}ino` found `Kino`; `STRASSE` (not `Straße`), dotless
/// `ıris` and dotted `İRİS` (not `Iris`), long `ſub` (not `Sub`) found nothing.
fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return false;
    }
    // Only U+0130 lowers to two characters (`i` and a combining dot): it stays itself.
    let low = |c: char| {
        let mut l = c.to_lowercase();
        match (l.next(), l.next()) {
            (Some(one), None) => one,
            _ => c,
        }
    };
    a.chars().map(low).eq(b.chars().map(low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::CategoryMapping;

    #[test]
    fn names_match_without_regard_to_case() {
        assert!(eq_ignore_case("Other", "oTHER"));
        assert!(eq_ignore_case("Ärger", "äRGER"));
        assert!(eq_ignore_case("Séries HD", "SÉRIES hd"));
        assert!(!eq_ignore_case("Ärger", "Arger"));
        assert!(!eq_ignore_case("ß", "SS"));
        assert!(eq_ignore_case("Straße", "STRAẞE"));
        assert!(eq_ignore_case("Kino", "\u{212a}ino"));
        assert!(!eq_ignore_case("Iris", "ıris"));
        assert!(!eq_ignore_case("Iris", "İRİS"));
        assert!(!eq_ignore_case("Sub", "ſub"));
        assert!(!eq_ignore_case("Ärger", "Ärge"));
    }

    fn caps() -> Caps {
        let m = |id: &str, cat: &str, desc: Option<&str>, default: bool| CategoryMapping {
            id: id.into(),
            cat: cat.into(),
            desc: desc.map(Into::into),
            default,
        };
        Caps {
            category_mappings: vec![
                m("1", "Movies", Some("Movies"), false),
                m("2", "TV/HD", Some("TV HD"), true),
                m("3", "TV/SD", None, true),
                m("x", "Audio", Some("Music"), false),
            ],
            ..Caps::default()
        }
    }

    #[test]
    fn custom_ids_as_prowlarr_gives_them() {
        for (id, custom) in [
            ("x", 162_993),
            ("a", 163_366),
            ("b", 155_273),
            ("A", 152_589),
            ("ab", 109_178),
            ("abc", 139_337),
            ("1a", 111_419),
            ("Other", 127_246),
            ("other", 138_096),
            ("movies", 112_696),
            ("Anime", 146_065),
            ("007", 100_007),
            ("1", 100_001),
        ] {
            assert_eq!(custom_id(id), custom, "{id}");
        }
    }

    #[test]
    fn standard_table() {
        assert_eq!(standard_id("Movies/HD"), Some(2040));
        assert_eq!(standard_id("movies/hd"), None);
        assert_eq!(parent(5045), 5000);
    }

    #[test]
    fn query_to_tracker() {
        let map = CategoryMap::new(&caps());
        assert_eq!(map.tracker_categories(&[]), ["2", "3"], "defaults when nothing is asked for");
        assert_eq!(map.tracker_categories(&[5000]), ["2", "3"], "a parent selects its children");
        assert_eq!(map.tracker_categories(&[5040]), ["2"]);
        assert_eq!(map.tracker_categories(&[100_001, 3000]), ["1", "x"]);
        assert!(map.tracker_categories(&[7000]).is_empty());
    }

    #[test]
    fn tracker_to_release() {
        let map = CategoryMap::new(&caps());
        assert_eq!(map.release_categories("1"), [2000, 100_001]);
        assert_eq!(map.release_categories("3"), [5030]);
        assert_eq!(map.release_categories("x"), [3000, 162_993], "a non-numeric id gets a hashed custom id");
        assert!(map.release_categories("9").is_empty());
        // In a list shared by the releases of a search (D-077), each release gets its ids even
        // when an earlier release already has them, and none twice.
        let mut shared = Vec::new();
        map.add_release_categories("1", &mut shared, 0);
        let second = shared.len();
        map.add_release_categories("1", &mut shared, second);
        map.add_release_categories("1", &mut shared, second);
        assert_eq!(shared, [2000, 100_001, 2000, 100_001]);
        let mut by_desc = Vec::new();
        map.add_desc_categories("TV HD", &mut by_desc, 0);
        assert_eq!(by_desc, [5040, 100_002]);
        assert_eq!(map.release_categories("X"), [3000, 162_993], "the tracker id's case does not matter (D-108)");
    }
}
