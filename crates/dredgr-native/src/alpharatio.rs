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
