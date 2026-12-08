//! Prowlarr's presets of Generic Newznab and Torznab: the Usenet sites (and three
//! torrent sites) it knows by name, each a base URL and API path to start an indexer from. Data
//! from Prowlarr's public schema API (`/api/v1/indexer/schema`, recorded by `cargo xt compare
//! presets`, checked against it by `compare_presets::replay`). A preset is only where an add
//! starts: an indexer made from one is a `newznab` or `torznab` indexer like any other (as in
//! Prowlarr, which keeps nothing of the preset either).

/// The kind of indexer a preset makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Newznab,
    Torznab,
}

/// One preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    /// dredgr's id for it: its name in lower case, runs of other characters as `-`.
    pub id: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    pub base_url: &'static str,
    pub api_path: &'static str,
    pub description: &'static str,
    pub language: &'static str,
    /// What the preset fills in as the indexer's additional parameters (appended to every
    /// request's query), if anything.
    pub additional_parameters: Option<&'static str>,
    /// The standard categories Prowlarr lists for it, each parent before its subcategories; an
    /// indexer made from it has the site's own, read from its caps.
    pub categories: &'static [u32],
}

const NEWZNAB: &str = "Newznab is an API search specification for Usenet";
const ALL: &[u32] = &[1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000];
const NO_OTHER: &[u32] = &[1000, 2000, 3000, 4000, 5000, 6000, 7000];
const ANIME: &[u32] = &[2000, 2020, 5000, 5070];

/// Every preset, in Prowlarr's order (its schema's). All are private sites.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "abnzb",
        name: "abNZB",
        kind: Kind::Newznab,
        base_url: "https://abnzb.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: &[2000, 3000, 4000, 5000, 6000, 7000, 8000],
    },
    Preset {
        id: "althub",
        name: "altHUB",
        kind: Kind::Newznab,
        base_url: "https://api.althub.co.za",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: &[2000, 3000, 4000, 5000, 7000],
    },
    Preset {
        id: "animetosho-usenet",
        name: "AnimeTosho (Usenet)",
        kind: Kind::Newznab,
        base_url: "https://feed.animetosho.org",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ANIME,
    },
    Preset {
        id: "dognzb",
        name: "DOGnzb",
        kind: Kind::Newznab,
        base_url: "https://api.dognzb.cr",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "drunkenslug",
        name: "DrunkenSlug",
        kind: Kind::Newznab,
        base_url: "https://drunkenslug.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: NO_OTHER,
    },
    Preset {
        id: "gingadaddy",
        name: "GingaDADDY",
        kind: Kind::Newznab,
        base_url: "https://www.gingadaddy.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: &[],
    },
    Preset {
        id: "miatrix",
        name: "Miatrix",
        kind: Kind::Newznab,
        base_url: "https://www.miatrix.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "newz69",
        name: "Newz69",
        kind: Kind::Newznab,
        base_url: "https://newz69.keagaming.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "ninjacentral",
        name: "NinjaCentral",
        kind: Kind::Newznab,
        base_url: "https://ninjacentral.co.za",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "nzb-life",
        name: "Nzb.life",
        kind: Kind::Newznab,
        base_url: "https://api.nzb.life",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "nzbcat",
        name: "NZBCat",
        kind: Kind::Newznab,
        base_url: "https://nzb.cat",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: NO_OTHER,
    },
    Preset {
        id: "nzbfinder",
        name: "NZBFinder",
        kind: Kind::Newznab,
        base_url: "https://nzbfinder.ws",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: &[2000, 3000, 5000, 6000, 7000],
    },
    Preset {
        id: "nzbgeek",
        name: "NZBgeek",
        kind: Kind::Newznab,
        base_url: "https://api.nzbgeek.info",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "nzbnoob",
        name: "NzbNoob",
        kind: Kind::Newznab,
        base_url: "https://www.nzbnoob.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: &[2000, 3000, 4000, 5000, 6000, 7000, 8000],
    },
    Preset {
        id: "nzbndx",
        name: "NZBNDX",
        kind: Kind::Newznab,
        base_url: "https://www.nzbndx.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "nzbplanet",
        name: "NzbPlanet",
        kind: Kind::Newznab,
        base_url: "https://api.nzbplanet.net",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: ALL,
    },
    Preset {
        id: "nzbstars",
        name: "NZBStars",
        kind: Kind::Newznab,
        base_url: "https://nzbstars.com",
        api_path: "/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: NO_OTHER,
    },
    Preset {
        id: "tabula-rasa",
        name: "Tabula Rasa",
        kind: Kind::Newznab,
        base_url: "https://www.tabula-rasa.pw",
        api_path: "/api/v1/api",
        description: NEWZNAB,
        language: "en-US",
        additional_parameters: None,
        categories: NO_OTHER,
    },
    Preset {
        id: "animetosho",
        name: "AnimeTosho",
        kind: Kind::Torznab,
        base_url: "https://feed.animetosho.org",
        api_path: "/api",
        description: "Anime NZB/DDL mirror",
        language: "en-US",
        additional_parameters: None,
        categories: ANIME,
    },
    Preset {
        id: "anthelion",
        name: "Anthelion",
        kind: Kind::Torznab,
        base_url: "https://anthelion.me",
        api_path: "/api.php",
        description: "Anthelion (ANT) is a Private Torrent Tracker for MOVIES",
        language: "en-US",
        additional_parameters: Some("&usetoken=none&freetorrent="),
        categories: &[2000],
    },
    Preset {
        id: "torrent-network",
        name: "Torrent Network",
        kind: Kind::Torznab,
        base_url: "https://tntracker.org",
        api_path: "/api/torznab/api",
        description: "Torrent Network (TN) is a GERMAN Private site for TV / MOVIES / GENERAL",
        language: "de-DE",
        additional_parameters: None,
        categories: &[],
    },
];

/// What a Generic Newznab base URL must not contain, in lower case, to be added without an API
/// key: Prowlarr's list (its `Prowlarr.Core.dll` literals; refused as recorded in
/// `presets.json`'s `key_probes`). Torznab has none.
const NEWZNAB_KEY_REQUIRED: &[&str] =
    &["nzbs.org", "nzb.life", "dognzb.cr", "nzbplanet.net", "nzbid.org", "nzbndx.com", "nzbindex.in"];

/// Whether a Generic Newznab site at `base_url` needs an API key to be added: its address, in
/// lower case, holds one of Prowlarr's names anywhere (`https://example.org/dognzb.cr/` too).
pub fn needs_api_key(kind: Kind, base_url: &str) -> bool {
    let url = base_url.to_ascii_lowercase();
    kind == Kind::Newznab && NEWZNAB_KEY_REQUIRED.iter().any(|n| url.contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_follow_the_names() {
        for (i, p) in PRESETS.iter().enumerate() {
            let id: String = p
                .name
                .to_ascii_lowercase()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join("-");
            assert_eq!(p.id, id, "{}", p.name);
            assert!(PRESETS[..i].iter().all(|o| o.id != p.id), "{} twice", p.id);
            assert!(
                crate::native::indexers::base_url_problem(p.base_url).is_none() && p.api_path.starts_with('/'),
                "{}",
                p.name
            );
            assert!(
                p.categories.iter().all(|c| dredgr_engine::categories::STANDARD.iter().any(|s| s.0 == *c)),
                "{}: a standard category",
                p.name
            );
        }
    }

    #[test]
    fn the_key_rule_matches_anywhere_in_any_case_for_newznab_only() {
        assert!(needs_api_key(Kind::Newznab, "https://API.DogNZB.CR"));
        assert!(needs_api_key(Kind::Newznab, "https://example.org/nzbplanet.net/"));
        assert!(!needs_api_key(Kind::Newznab, "https://api.nzbgeek.info"));
        assert!(!needs_api_key(Kind::Torznab, "https://api.dognzb.cr"));
    }
}
