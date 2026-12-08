//! DICMusic, a Chinese music tracker on the Gazelle base, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/DICMusic.cs` and `Gazelle/*.cs` speak (read as data, the
//! custom-code rule); no API documentation could be read without an account. Checked against
//! Prowlarr in the mock: goldens `native/dicmusic.json` and `dicmusic-clock.json` (`cargo xt
//! compare native dicmusic`), replayed by `compare_native::replay`.
//!
//! All of it is the Gazelle base's: it logs in, keeps its session and grabs on GreatPosterWall's
//! runs ([`GreatPosterWall`](crate::greatposterwall::GreatPosterWall) of `Kind::DicMusic`: the
//! login by form, or a `cookie` setting sent as given and never logged in, which wins over
//! credentials), asks the base's address and reads with the base's parser
//! ([`crate::gazelle`]). What is its own is here: the settings, the caps (music searches; its
//! two categories, `1` Music and `2` Applications).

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
        required: false,
        default: "",
    },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: false,
        default: "",
    },
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "Use the Cookie field only if 2FA is enabled for your account, leave it empty otherwise.",
        required: false,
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
];

pub const SPEC: Spec = Spec {
    id: "dicmusic",
    name: "DICMusic",
    implementation: "DICMusic",
    description: "DICMusic is a CHINESE Private Torrent Tracker for MUSIC",
    language: "zh-CN",
    links: &["https://dicmusic.com/"],
    legacy: &["https://dicmusic.club/"],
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
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[("1", 3000, "Music"), ("2", 4000, "Applications")];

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
        music: Mode { params: vec!["q", "album", "artist", "label", "year"] },
        map: CategoryMap { mappings },
        ..Caps::default()
    }
}
