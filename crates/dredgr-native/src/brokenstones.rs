//! BrokenStones, a tracker of macOS and iOS apps and games on the Gazelle base, whose
//! protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/BrokenStones.cs` and `Gazelle/*.cs` speak
//! (read as data, the custom-code rule); no API documentation could be read without an account.
//! Checked against Prowlarr in the mock: goldens `native/brokenstones.json` and
//! `brokenstones-clock.json` (`cargo xt compare native brokenstones`), replayed by
//! `compare_native::replay`.
//!
//! All of it is the Gazelle base's: it logs in, keeps its session and grabs on GreatPosterWall's
//! runs ([`GreatPosterWall`](crate::greatposterwall::GreatPosterWall) of `Kind::BrokenStones`:
//! the login by form, no cookie setting, both credentials required as Secret Cinema's), asks the
//! base's address and reads with the base's parser ([`crate::gazelle`]) as DICMusic does. What is
//! its own is here: the settings, the caps (basic searches only; its eight categories, several on
//! one standard category: a search for one asks for each of them).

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
    id: "brokenstones",
    name: "BrokenStones",
    implementation: "BrokenStones",
    description: "Broken Stones is a Private site for MacOS and iOS APPS / GAMES",
    language: "en-US",
    links: &["https://brokenstones.is/"],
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

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 4030, "MacOS Apps"),
    ("2", 4030, "MacOS Games"),
    ("3", 4060, "iOS Apps"),
    ("4", 4060, "iOS Games"),
    ("5", 8000, "Graphics"),
    ("6", 3000, "Audio"),
    ("7", 8000, "Tutorials"),
    ("8", 8000, "Other"),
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
        map: CategoryMap { mappings },
        ..Caps::default()
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::{Query, SearchType};

    use crate::Native;
    use crate::greatposterwall::{GreatPosterWall, Kind};

    const BASE: &str = "https://brokenstones.is/";

    fn bs() -> GreatPosterWall {
        GreatPosterWall::new(Kind::BrokenStones, BASE.into(), |n| match n {
            "username" => "u",
            "password" => "p-fake",
            _ => "",
        })
        .expect("valid")
    }

    /// A standard category asks for every site category on it, a parent for its children's
    /// too, in the site's order (golden `native/brokenstones.json`, `cats-*`); a mode the caps
    /// lack asks as a basic search.
    #[test]
    fn categories_ask_every_site_category_on_them() {
        let t = bs();
        let at = |rest: &str| Some(format!("{BASE}ajax.php?action=browse&order_by=time&order_way=desc{rest}"));
        let cats = |c: Vec<u32>| Query { kind: SearchType::Search, categories: c, ..Query::default() };
        for (c, want) in [
            (vec![4030], at("&filter_cat[1]=1&filter_cat[2]=1")),
            (vec![4060], at("&filter_cat[3]=1&filter_cat[4]=1")),
            (vec![8000], at("&filter_cat[5]=1&filter_cat[7]=1&filter_cat[8]=1")),
            (vec![3000], at("&filter_cat[6]=1")),
            (vec![4000], at("&filter_cat[1]=1&filter_cat[2]=1&filter_cat[3]=1&filter_cat[4]=1")),
            (vec![2000], None),
        ] {
            assert_eq!(t.search_url(&cats(c.clone())), want, "{c:?}");
        }
        let music = Query { kind: SearchType::Music, q: Some("Some App".into()), ..Query::default() };
        assert_eq!(t.search_url(&music), at("&searchstr=Some+App"));
    }

    /// Both credentials required (no cookie setting, `GazelleSettings`); its session is cookies.
    #[test]
    fn settings_are_gazelles() {
        let made = |s: &[(&str, &str)]| {
            Native::new(
                "brokenstones",
                BASE,
                &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>(),
            )
        };
        assert!(made(&[("username", "u")]).is_err());
        assert!(made(&[("cookie", "session=c-9")]).is_err());
        assert!(
            made(&[("username", "u"), ("password", "p-fake")]).is_ok_and(|n| n.spec().name == "BrokenStones")
                && crate::session_is_cookies("brokenstones")
        );
    }
}
