//! AlphaRatio, a general tracker (0day, TV, movies) on the Gazelle base, whose protocol
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/AlphaRatio.cs` and `Gazelle/*.cs` speak (read as
//! data, the custom-code rule); no API documentation could be read without an account.
//! Checked against Prowlarr in the mock: goldens `native/alpharatio.json` and
//! `alpharatio-clock.json` (`cargo xt compare native alpharatio`), replayed by
//! `compare_native::replay`.
//!
//! BrokenStones' in all but these: it logs in, keeps its session and grabs on
//! GreatPosterWall's runs ([`GreatPosterWall`](crate::greatposterwall::GreatPosterWall) of
//! `Kind::AlphaRatio`), asks the base's address and reads with the base's parser
//! ([`crate::gazelle`]). Its own: the settings (`freeleechOnly` asks `freetorrent=1`,
//! `excludeScene` asks `scene=0`), the site pages itself (`page` from the offset and the limit;
//! pages of 50), its caps (TV searches with season and episode, movie searches with a term; 30
//! categories, several on one standard category), 3 s between requests.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};

use crate::greatposterwall::TOKENS;
use crate::{Setting, SettingKind, Spec};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "Site Username",
        required: true,
        default: "",
    },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: true,
        default: "",
    },
    Setting {
        name: "useFreeleechToken",
        label: "Use Freeleech Tokens",
        kind: SettingKind::Select(TOKENS),
        help: "When to use freeleech tokens",
        required: false,
        default: "0",
    },
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech releases only",
        required: false,
        default: "false",
    },
    Setting {
        name: "excludeScene",
        label: "Exclude SCENE",
        kind: SettingKind::Checkbox,
        help: "Exclude SCENE releases from results",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "alpharatio",
    name: "AlphaRatio",
    implementation: "AlphaRatio",
    description: "AlphaRatio(AR) is a Private Torrent Tracker for 0DAY / GENERAL",
    language: "en-US",
    links: &["https://alpharatio.cc/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "dicmusic-out-of-range",
        "dicmusic-group-time",
        "dicmusic-cover",
        "dicmusic-token-retry",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's `RateLimit` for it.
pub const SPACING: Duration = Duration::from_secs(3);

/// The site's page, what the caps offer.
const PAGE: u32 = 50;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5030, "TvSD"),
    ("2", 5040, "TvHD"),
    ("3", 5045, "TvUHD"),
    ("4", 5030, "TvDVDRip"),
    ("5", 5030, "TvPackSD"),
    ("6", 5040, "TvPackHD"),
    ("7", 5045, "TvPackUHD"),
    ("8", 2030, "MovieSD"),
    ("9", 2040, "MovieHD"),
    ("10", 2045, "MovieUHD"),
    ("11", 2030, "MoviePackSD"),
    ("12", 2040, "MoviePackHD"),
    ("13", 2045, "MoviePackUHD"),
    ("14", 6000, "MovieXXX"),
    ("15", 2050, "Bluray"),
    ("16", 5070, "AnimeSD"),
    ("17", 5070, "AnimeHD"),
    ("18", 4050, "GamesPC"),
    ("19", 1040, "GamesxBox"),
    ("20", 1180, "GamesPS"),
    ("21", 1030, "GamesNin"),
    ("22", 4010, "AppsWindows"),
    ("23", 4030, "AppsMAC"),
    ("24", 4010, "AppsLinux"),
    ("25", 4040, "AppsMobile"),
    ("26", 6000, "0dayXXX"),
    ("27", 7000, "eBook"),
    ("28", 3030, "AudioBook"),
    ("29", 3050, "Music"),
    ("30", 8000, "Misc"),
];

pub(crate) fn caps() -> Caps {
    let mappings = CATEGORIES
        .iter()
        .map(|&(tracker, standard, desc)| Mapping {
            tracker: tracker.into(),
            standard,
            custom: Some(custom_id(tracker)),
            desc: Some(desc.into()),
            default: false,
        })
        .collect();
    Caps {
        limits: Some((PAGE, PAGE)),
        search: Mode { params: vec!["q"] },
        tv: Mode { params: vec!["q", "season", "ep"] },
        movie: Mode { params: vec!["q"] },
        map: CategoryMap { mappings },
        ..Caps::default()
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::{Query, SearchType};

    use crate::Native;
    use crate::greatposterwall::{GreatPosterWall, Kind};

    const BASE: &str = "https://alpharatio.cc/";

    fn ar(extra: &[(&'static str, &'static str)]) -> GreatPosterWall {
        let settings: Vec<(&str, &str)> =
            [("username", "u"), ("password", "p-fake")].into_iter().chain(extra.iter().copied()).collect();
        GreatPosterWall::new(Kind::AlphaRatio, BASE.into(), |n| {
            settings.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| v)
        })
        .expect("valid")
    }

    fn at(rest: &str) -> Option<String> {
        Some(format!("{BASE}ajax.php?action=browse&order_by=time&order_way=desc{rest}"))
    }

    /// A standard category asks for every site category on it (a parent its children's too),
    /// in the site's order; the settings ask `freetorrent=1` and `scene=0`, an offset its page,
    /// after the categories (golden `native/alpharatio.json`, `cats-*`, `ar-*`).
    #[test]
    fn requests_are_prowlarrs() {
        let t = ar(&[]);
        let cats = |c: Vec<u32>| Query { kind: SearchType::Search, categories: c, ..Query::default() };
        for (c, want) in [
            (vec![5030], at("&filter_cat[1]=1&filter_cat[4]=1&filter_cat[5]=1")),
            (vec![6000], at("&filter_cat[14]=1&filter_cat[26]=1")),
            (vec![2060], None),
        ] {
            assert_eq!(t.search_url(&cats(c.clone())), want, "{c:?}");
        }
        let tv = Query {
            kind: SearchType::Tv,
            q: Some("Some Show".into()),
            season: Some("1".into()),
            ep: Some("2".into()),
            ..Query::default()
        };
        assert_eq!(t.search_url(&tv), at("&searchstr=Some+Show+S01E02"));
        let paged = |limit, offset| Query {
            kind: SearchType::Search,
            q: Some("x".into()),
            limit,
            offset,
            categories: vec![5040],
            ..Query::default()
        };
        let both = ar(&[("freeleechOnly", "true"), ("excludeScene", "true")]);
        assert_eq!(
            both.search_url(&paged(Some(50), Some(50))),
            at("&searchstr=x&filter_cat[2]=1&filter_cat[6]=1&freetorrent=1&scene=0&page=2")
        );
        assert_eq!(
            ar(&[("excludeScene", "true")]).search_url(&paged(Some(30), Some(45))),
            at("&searchstr=x&filter_cat[2]=1&filter_cat[6]=1&scene=0&page=2")
        );
        assert_eq!(t.search_url(&paged(Some(50), None)), at("&searchstr=x&filter_cat[2]=1&filter_cat[6]=1"));
    }

    /// Both credentials required (`GazelleSettings`); its session is cookies; 3 s between
    /// requests.
    #[test]
    fn settings_are_gazelles() {
        let made = |s: &[(&str, &str)]| {
            Native::new("alpharatio", BASE, &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>())
        };
        assert!(made(&[("username", "u")]).is_err());
        assert!(made(&[("cookie", "session=c-9")]).is_err());
        let n = made(&[("username", "u"), ("password", "p-fake")]).expect("valid");
        assert!(n.spec().name == "AlphaRatio" && crate::session_is_cookies("alpharatio"));
        assert_eq!(n.spacing(), super::SPACING);
    }
}
