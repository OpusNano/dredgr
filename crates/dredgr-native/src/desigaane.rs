//! DesiGaane, a tracker of Desi music on the Gazelle base, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/DesiGaane.cs` and `Gazelle/*.cs` speak (read as data, the
//! custom-code rule); no API documentation could be read without an account. Checked against
//! Prowlarr in the mock: goldens `native/desigaane.json` and `desigaane-clock.json` (`cargo xt
//! compare native desigaane`), replayed by `compare_native::replay`.
//!
//! All of it is the Gazelle base's, as BrokenStones' ([`crate::brokenstones`]): it logs in, keeps
//! its session and grabs on GreatPosterWall's runs
//! ([`GreatPosterWall`](crate::greatposterwall::GreatPosterWall) of `Kind::DesiGaane`: the login
//! by form, no cookie setting, both credentials required), asks the base's address and reads with
//! the base's parser ([`crate::gazelle`]). What is its own is here: the settings, the caps (basic
//! searches only; one category, `1` Music on Audio).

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
];

pub const SPEC: Spec = Spec {
    id: "desigaane",
    name: "DesiGaane",
    implementation: "DesiGaane",
    description: "DesiGaane is a Private Torrent Tracker for DESI MUSIC",
    language: "en-US",
    links: &["https://desigaane.rocks/"],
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
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

pub(crate) fn caps() -> Caps {
    let mappings = vec![Mapping {
        tracker: "1".into(),
        standard: 3000,
        custom: Some(custom_id("1")),
        desc: Some("Music".into()),
        default: false,
    }];
    Caps {
        limits: Some((PAGE, PAGE)),
        search: Mode { params: vec!["q"] },
        map: CategoryMap { mappings },
        ..Caps::default()
    }
}
