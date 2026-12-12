//! dredgr-native: the trackers dredgr runs from code rather than from a definition.
//!
//! Each tracker is written after reading Prowlarr's implementation of it for the tracker's
//! protocol and edge cases (the custom-code rule) and is checked against Prowlarr in the mock
//! only, never against the live site: its coverage level is `prowlarr-only`.
//!
//! A tracker speaks the engine's step shape ([`dredgr_engine::search::Run`]): it says which
//! request it needs next, the caller sends it and feeds back the answer, and at the end it gives
//! releases or a typed error. No I/O happens here. The session is the engine's
//! [`Session`]: a tracker that logs in with a token keeps it there under a name of its own
//! (AvistaZ: `token`), so the server keeps and saves it as it keeps a definition's cookies,
//! and runs one login at a time per indexer.
//!
//! ```
//! use dredgr_native::Native;
//! let settings = [("username".to_string(), "u".to_string()), ("password".to_string(), "p".to_string()), ("pid".to_string(), "x".to_string())];
//! let avistaz = Native::new("avistaz", "https://avistaz.to/", &settings).expect("valid settings");
//! assert_eq!(avistaz.spec().name, "AvistaZ");
//! ```

#![forbid(unsafe_code)]

use std::time::Duration;

use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::Session;
use dredgr_engine::newznab::Caps;
use dredgr_engine::release::Releases;
use dredgr_engine::search::{Outcome, Query, Response, Run, SearchError, Step, Unread};

/// Declares a tracker's `Selectors` struct and the `selectors()` accessor that compiles them
/// once. `$site` is the tracker's possessive name, for the panic message of a bad selector.
macro_rules! selectors {
    ($site:literal; $($name:ident: $css:literal,)+) => {
        struct Selectors {
            $($name: dredgr_engine::css::Selector,)+
        }

        fn selectors() -> &'static Selectors {
            static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
            S.get_or_init(|| Selectors {
                $($name: dredgr_engine::css::Selector::new($css)
                    .expect(concat!($site, " selectors compile")),)+
            })
        }
    };
}

pub mod alpharatio;
pub mod anidex;
pub mod anidub;
pub mod anilibria;
pub mod animebytes;
pub mod audiobookbay;
pub mod avistaz;
pub mod bakabt;
pub mod beyondhd;
pub mod bithdtv;
pub mod brokenstones;
pub mod btn;
pub mod desigaane;
pub mod dicmusic;
pub mod dontorrent;
pub mod filelist;
mod gazelle;
pub mod gazellegames;
pub mod greatposterwall;
pub mod hdbits;
pub mod hdtorrents;
pub mod headphones;
pub mod immortalseed;
pub mod iptorrents;
mod kept;
pub mod knaben;
mod lenient;
pub mod libble;
pub mod lostfilm;
mod md5;
pub mod mejortorrent;
pub mod mteamtp;
pub mod myanonamouse;
pub mod nebulance;
mod newton;
pub mod norbits;
pub mod nzbindex;
pub mod pixelhd;
pub mod pretome;
pub mod ptp;
pub mod redacted;
pub mod revolutiontt;
pub mod rutracker;
pub mod scenehd;
pub mod secretcinema;
mod sha256;
mod shape;
mod shared;
pub mod shazbat;
pub mod simurg;
pub mod speedapp;
pub mod speedcd;
mod strict;
pub mod subsplease;
pub mod tamilmv;
pub mod term;
pub mod toloka;
pub mod torrentbytes;
pub mod torrentday;
pub mod torrentnetwork;
pub mod torrentpotato;
pub mod torrentrss;
pub mod torrentscsv;
pub mod torrentsyndikat;
pub mod uniotaku;
pub mod xspeeds;

/// What kind of value a setting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Text,
    /// Text that is a secret: never shown back or logged.
    Password,
    /// `true` or `false`.
    Checkbox,
    /// Any of these options, `(value, label)`, written as values joined by commas (HDBits'
    /// codecs); none chosen is no filter.
    MultiSelect(&'static [(&'static str, &'static str)]),
    /// One of these options, `(value, label)`, its value as text (IPTorrents' sort order).
    Select(&'static [(&'static str, &'static str)]),
    /// A decimal number, as text (Torrent RSS Feed's default size in MB); empty for none.
    Number,
}

/// A setting a native tracker asks for, as its schema lists it.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: SettingKind,
    pub help: &'static str,
    /// The add is refused without a value (one of spaces only counts as none).
    pub required: bool,
    /// The value an indexer that does not set it has, as text (`false`, `true` for a checkbox);
    /// empty for none.
    pub default: &'static str,
}

impl Setting {
    const fn new(kind: SettingKind, name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { name, label, kind, help, required: false, default: "" }
    }

    /// A text setting; `required` refuses an add without a value.
    pub const fn text(name: &'static str, label: &'static str, help: &'static str, required: bool) -> Self {
        Self { required, ..Self::new(SettingKind::Text, name, label, help) }
    }

    /// A secret text setting (see [`Setting::secret`]); `required` refuses an add without a value.
    pub const fn password(name: &'static str, label: &'static str, help: &'static str, required: bool) -> Self {
        Self { required, ..Self::new(SettingKind::Password, name, label, help) }
    }

    /// An optional checkbox, off unless set.
    pub const fn checkbox(name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { default: "false", ..Self::new(SettingKind::Checkbox, name, label, help) }
    }

    /// An optional checkbox, on unless unset.
    pub const fn checkbox_on(name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { default: "true", ..Self::new(SettingKind::Checkbox, name, label, help) }
    }

    /// An optional number.
    pub const fn number(name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self::new(SettingKind::Number, name, label, help)
    }

    /// An optional set of `options`; none chosen means all.
    pub const fn multi_select(
        name: &'static str,
        label: &'static str,
        help: &'static str,
        options: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self::new(SettingKind::MultiSelect(options), name, label, help)
    }

    /// An optional choice of `options`, `default` (an option's value) chosen unless set.
    pub const fn select(
        name: &'static str,
        label: &'static str,
        help: &'static str,
        options: &'static [(&'static str, &'static str)],
        default: &'static str,
    ) -> Self {
        Self { default, ..Self::new(SettingKind::Select(options), name, label, help) }
    }

    /// The user name most trackers log in with, required.
    pub const USERNAME: Self = Self::text("username", "Username", "Site Username", true);
    /// The password most trackers log in with, required.
    pub const PASSWORD: Self = Self::password("password", "Password", "Site Password", true);
    /// When to spend freeleech tokens, as Gazelle-family trackers ask.
    pub const FREELEECH_TOKEN: Self = Self::select(
        "useFreeleechToken",
        "Use Freeleech Tokens",
        "When to use freeleech tokens",
        greatposterwall::TOKENS,
        "0",
    );
    /// The freeleech-only switch most Gazelle-family trackers share.
    pub const FREELEECH_ONLY: Self =
        Self::checkbox("freeleechOnly", "Freeleech Only", "Search freeleech releases only");

    /// Whether the value is a secret, written and never shown again: a password's. A user name
    /// is shown, as Prowlarr shows it, but kept out of logs and error answers with the secrets
    /// ([`Native::secrets`]).
    pub fn secret(&self) -> bool {
        self.kind == SettingKind::Password
    }
}

/// A native tracker as the catalogue lists it.
#[derive(Debug)]
pub struct Spec {
    /// The name an indexer's configuration names it by (`avistaz`).
    pub id: &'static str,
    /// Its name as Prowlarr shows it (`AvistaZ`, `BroadcasTheNet`).
    pub name: &'static str,
    /// Prowlarr's implementation of it, as its schema and a backup name it (`AvistaZ`,
    /// `BroadcastheNet`): what the importer matches.
    pub implementation: &'static str,
    pub description: &'static str,
    /// The site's language (`en-US`).
    pub language: &'static str,
    /// The site's addresses, the first the default.
    pub links: &'static [&'static str],
    /// The site's old addresses (Prowlarr's `LegacyUrls`, as its schema lists them): an indexer
    /// at one of them, written exactly so, is sent to the first of `links` (`dredgr_engine::definition::current_link`).
    pub legacy: &'static [&'static str],
    pub privacy: Privacy,
    pub settings: &'static [Setting],
    /// The Prowlarr version its golden was recorded with (`verify/golden/prowlarr-<v>/native/`):
    /// what it is verified against, in the mock only (`prowlarr-only`); for a tracker of
    /// [`JACKETT_ONLY`], the Jackett version (`verify/golden/jackett-<v>/native/`).
    pub compared_with: &'static str,
    /// The differences from Prowlarr (Jackett for a tracker of [`JACKETT_ONLY`]) kept
    /// deliberately, as `verify/EXPLAINED.toml` names them.
    pub declared: &'static [&'static str],
    /// The site pages itself: a search past the first page (`offset`) is asked of it
    /// (PassThePopcorn's `page`); otherwise it is answered empty without asking (AvistaZ,
    /// observed).
    pub pages: bool,
    /// Settings whose value must be one of these lengths, counted as .NET counts (UTF-16
    /// units), when set (BeyondHD's keys, 32; AnimeBytes' passkey, 32, 48 or 56): Prowlarr's
    /// validator.
    pub lengths: &'static [(&'static str, &'static [usize])],
    /// The query limit an indexer of it is offered, per hour, where Prowlarr pre-fills one
    /// (PassThePopcorn, BroadcasTheNet, FileList: 150 an hour, its schema's `baseSettings`;
    /// `verify/golden/<prowlarr>/schema/`): what `/definitions` offers, not what an add that leaves
    /// `queryLimit` out takes.
    pub query_limit: Option<u32>,
}

impl Spec {
    /// What most trackers share, for `..Spec::DEFAULT`: the fields a tracker always sets (`id`,
    /// `name`, `implementation`, `description`, `links`, `settings`, `compared_with`) are empty.
    pub const DEFAULT: Self = Self {
        id: "",
        name: "",
        implementation: "",
        description: "",
        language: "en-US",
        links: &[],
        legacy: &[],
        privacy: Privacy::Private,
        settings: &[],
        compared_with: "",
        declared: &[],
        pages: false,
        lengths: &[],
        query_limit: None,
    };
}

/// The category map of a table of (tracker id, standard category, description): each id is also
/// offered as the custom category `100000 + id`.
pub(crate) fn category_map(table: &[(&str, u32, &str)]) -> dredgr_engine::categories::CategoryMap {
    use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
    let mappings = table
        .iter()
        .map(|&(tracker, standard, desc)| Mapping {
            tracker: tracker.to_string(),
            standard,
            custom: Some(custom_id(tracker)),
            desc: Some(desc.to_string()),
            default: false,
        })
        .collect();
    CategoryMap { mappings }
}

/// The category map of a table of (tracker id, standard category), without custom categories.
pub(crate) fn plain_category_map(table: &[(&str, u32)]) -> dredgr_engine::categories::CategoryMap {
    use dredgr_engine::categories::{CategoryMap, Mapping};
    let mappings = table
        .iter()
        .map(|&(tracker, standard)| Mapping {
            tracker: tracker.to_string(),
            standard,
            custom: None,
            desc: None,
            default: false,
        })
        .collect();
    CategoryMap { mappings }
}

/// The trackers Prowlarr has no indexer for, verified against Jackett instead (their
/// `compared_with` is the Jackett version).
pub const JACKETT_ONLY: &[&str] =
    &["simurg", "torrentnetwork", "anilibria", "audiobookbay", "mejortorrent", "dontorrent", "lostfilm", "tamilmv"];

/// Every native tracker.
pub const TRACKERS: &[&Spec] = &[
    &gazellegames::SPEC,
    &myanonamouse::SPEC,
    &headphones::SPEC,
    &nzbindex::SPEC,
    &shazbat::SPEC,
    &torrentscsv::SPEC,
    &torrentpotato::SPEC,
    &knaben::SPEC,
    &toloka::SPEC,
    &rutracker::SPEC,
    &anidub::SPEC,
    &lostfilm::SPEC,
    &subsplease::SPEC,
    &anidex::SPEC,
    &bakabt::SPEC,
    &avistaz::AVISTAZ.spec,
    &avistaz::CINEMAZ.spec,
    &avistaz::PRIVATEHD.spec,
    &avistaz::EXOTICAZ.spec,
    &avistaz::ANIMEZ.spec,
    &ptp::SPEC,
    &btn::SPEC,
    &hdbits::SPEC,
    &beyondhd::SPEC,
    &filelist::SPEC,
    &iptorrents::SPEC,
    &torrentday::SPEC,
    &animebytes::SPEC,
    &torrentrss::SPEC,
    &torrentrss::SHOWRSS,
    &nebulance::SPEC,
    &mteamtp::SPEC,
    &greatposterwall::SPEC,
    &redacted::REDACTED.spec,
    &redacted::ORPHEUS.spec,
    &simurg::SPEC,
    &secretcinema::SPEC,
    &dicmusic::SPEC,
    &brokenstones::SPEC,
    &desigaane::SPEC,
    &libble::SPEC,
    &hdtorrents::SPEC,
    &speedcd::SPEC,
    &xspeeds::SPEC,
    &torrentbytes::SPEC,
    &revolutiontt::SPEC,
    &bithdtv::SPEC,
    &pixelhd::SPEC,
    &scenehd::SPEC,
    &speedapp::SPEEDAPP.spec,
    &speedapp::RETROFLIX.spec,
    &torrentnetwork::SPEC,
    &anilibria::SPEC,
    &audiobookbay::SPEC,
    &mejortorrent::SPEC,
    &dontorrent::SPEC,
    &tamilmv::SPEC,
    &norbits::SPEC,
    &alpharatio::SPEC,
    &immortalseed::SPEC,
    &pretome::SPEC,
    &uniotaku::SPEC,
    &torrentsyndikat::SPEC,
];

/// Whether the tracker of that id is a Usenet indexer: its releases nzb files, written as
/// Newznab's and synced to the apps as a Newznab indexer (NZBIndex); every other is a
/// torrent tracker.
pub fn usenet(id: &str) -> bool {
    matches!(id, "headphones" | "nzbindex")
}

/// The tracker of that id.
pub fn spec(id: &str) -> Option<&'static Spec> {
    TRACKERS.iter().copied().find(|s| s.id == id)
}

/// A session's values by name, as `dredgr_engine::login::Session` keeps them.
pub type SessionValues = Vec<(String, String)>;

/// The login session Prowlarr keeps for an indexer of this implementation in its stored
/// settings, as dredgr's session holds it: AvistaZ's family writes each login's token
/// into the setting `token` (observed, `native/avistaz.json` group `kept`), its `IndexerStatus`
/// row keeping no cookies; the SpeedApp family its token in `apiKey` (observed `native/speedapp.json`
/// group `kept`). The setting's name, and the session from its value (`None` when
/// empty); `None` for the others, which keep none there.
pub fn stored_session(
    implementation: &str,
    stored: &serde_json::Value,
) -> Option<(&'static str, Option<SessionValues>)> {
    // GazelleGames keeps the passkey its add's test asked for there.
    if implementation == gazellegames::SPEC.implementation {
        return Some((
            gazellegames::STORED_PASSKEY,
            gazellegames::session_of(
                stored.get(gazellegames::STORED_PASSKEY).and_then(serde_json::Value::as_str).unwrap_or(""),
            ),
        ));
    }
    if speedapp::MEMBERS.iter().any(|m| m.spec.implementation == implementation) {
        return Some((
            speedapp::STORED_TOKEN,
            speedapp::session_of(stored.get(speedapp::STORED_TOKEN).and_then(serde_json::Value::as_str).unwrap_or("")),
        ));
    }
    let family = avistaz::MEMBERS.iter().any(|m| m.spec.implementation == implementation);
    family.then(|| {
        (
            avistaz::STORED_TOKEN,
            avistaz::session_of(stored.get(avistaz::STORED_TOKEN).and_then(serde_json::Value::as_str).unwrap_or("")),
        )
    })
}

/// Whether a native tracker's login session is its cookies, which Prowlarr keeps in the
/// indexer's status row as it keeps a definition's (observed GreatPosterWall `login`, `stored`:
/// `status_cookies`; Secret Cinema's, DICMusic's, BrokenStones', DesiGaane's, Libble's, HD-Torrents', Speed.CD's, XSpeeds', TorrentBytes', RevolutionTT's, NorBits', AlphaRatio's, ImmortalSeed's, PreToMe's and UniOtaku's the same): an import takes
/// them as it takes a definition's.
pub fn session_is_cookies(id: &str) -> bool {
    id == myanonamouse::SPEC.id
        || id == shazbat::SPEC.id
        || id == toloka::SPEC.id
        || id == rutracker::SPEC.id
        || id == anidub::SPEC.id
        || id == lostfilm::SPEC.id
        || id == bakabt::SPEC.id
        || id == greatposterwall::SPEC.id
        || id == secretcinema::SPEC.id
        || id == dicmusic::SPEC.id
        || id == brokenstones::SPEC.id
        || id == desigaane::SPEC.id
        || id == libble::SPEC.id
        || id == hdtorrents::SPEC.id
        || id == speedcd::SPEC.id
        || id == xspeeds::SPEC.id
        || id == torrentbytes::SPEC.id
        || id == revolutiontt::SPEC.id
        || id == norbits::SPEC.id
        || id == alpharatio::SPEC.id
        || id == immortalseed::SPEC.id
        || id == pretome::SPEC.id
        || id == uniotaku::SPEC.id
}

/// A configured native tracker: its settings read and checked, its caps built.
#[derive(Debug)]
pub enum Native {
    GazelleGames(gazellegames::GazelleGames),
    MyAnonamouse(myanonamouse::MyAnonamouse),
    Headphones(headphones::Headphones),
    NzbIndex(nzbindex::NzbIndex),
    Shazbat(shazbat::Shazbat),
    TorrentsCsv(torrentscsv::TorrentsCsv),
    Knaben(knaben::Knaben),
    /// TorrentPotato (an API URL of its own).
    TorrentPotato(torrentpotato::TorrentPotato),
    Toloka(toloka::Toloka),
    RuTracker(rutracker::RuTracker),
    Anidub(anidub::Anidub),
    LostFilm(lostfilm::LostFilm),
    /// Anilibria (a public site: no login).
    Anilibria(anilibria::Anilibria),
    /// AudioBook Bay (a public site: no login).
    AudioBookBay(audiobookbay::AudioBookBay),
    /// MejorTorrent (a public site: no login).
    MejorTorrent(mejortorrent::MejorTorrent),
    /// DonTorrent (a public site: no login).
    DonTorrent(dontorrent::DonTorrent),
    /// 1TamilMV (a public site: no login).
    TamilMv(tamilmv::TamilMv),
    SubsPlease(subsplease::SubsPlease),
    Anidex(anidex::Anidex),
    BakaBt(bakabt::BakaBt),
    /// A member of the AvistaZ family (AvistaZ, CinemaZ, PrivateHD, ExoticaZ, AnimeZ).
    AvistaZ(avistaz::AvistaZ),
    Ptp(ptp::Ptp),
    Btn(btn::Btn),
    HdBits(hdbits::HdBits),
    BeyondHd(beyondhd::BeyondHd),
    FileList(filelist::FileList),
    IpTorrents(iptorrents::IpTorrents),
    TorrentDay(torrentday::TorrentDay),
    AnimeBytes(animebytes::AnimeBytes),
    TorrentRss(torrentrss::TorrentRss),
    Nebulance(nebulance::Nebulance),
    MTeamTp(mteamtp::MTeamTp),
    /// GreatPosterWall, Secret Cinema, DICMusic, BrokenStones, DesiGaane and AlphaRatio (one login by form).
    GreatPosterWall(greatposterwall::GreatPosterWall),
    /// Redacted and Orpheus.
    Redacted(redacted::Redacted),
    Simurg(simurg::Simurg),
    /// Libble (a login by form, HTML pages).
    Libble(libble::Libble),
    /// HD-Torrents (a login by form, HTML pages).
    HdTorrents(hdtorrents::HdTorrents),
    SpeedCd(speedcd::SpeedCd),
    /// XSpeeds (a login by form, HTML pages).
    XSpeeds(xspeeds::XSpeeds),
    /// TorrentBytes (a login by form, ISO-8859-1 HTML pages).
    TorrentBytes(torrentbytes::TorrentBytes),
    /// RevolutionTT (a login by form after its login page, HTML pages).
    RevolutionTt(revolutiontt::RevolutionTt),
    /// BitHDTV (no login: the user's cookie; HTML pages).
    BitHdtv(bithdtv::BitHdtv),
    /// PiXELHD (no login: the user's cookie and agent; HTML pages).
    PixelHd(pixelhd::PixelHd),
    /// SceneHD (no login: the user's passkey; a JSON API).
    SceneHd(scenehd::SceneHd),
    TorrentSyndikat(torrentsyndikat::TorrentSyndikat),
    /// A member of the SpeedApp family (SpeedApp.io, RetroFlix).
    SpeedApp(speedapp::SpeedApp),
    TorrentNetwork(torrentnetwork::TorrentNetwork),
    /// NorBits (a login in three requests, HTML pages).
    NorBits(norbits::NorBits),
    /// ImmortalSeed (a form login, HTML pages).
    ImmortalSeed(immortalseed::ImmortalSeed),
    /// PreToMe (a form login with a pin, HTML pages).
    PreToMe(pretome::PreToMe),
    /// UniOtaku (a form login, JSON answers of HTML cells, files behind the details page).
    Uniotaku(uniotaku::Uniotaku),
}

impl Native {
    /// The tracker `id` at `base_url` with `settings` (by name, as text; checkboxes `true` or
    /// `false`). Refused: an unknown tracker, a base URL that is not absolute, a setting the
    /// tracker does not have, a required one missing or empty.
    pub fn new(id: &str, base_url: &str, settings: &[(String, String)]) -> Result<Native, String> {
        let spec = spec(id).ok_or_else(|| {
            format!("no native tracker {id} (known: {})", TRACKERS.iter().map(|s| s.id).collect::<Vec<_>>().join(", "))
        })?;
        if let Some((k, _)) = settings.iter().find(|(k, _)| !spec.settings.iter().any(|s| s.name == k)) {
            return Err(format!("{}: no setting {k}", spec.name));
        }
        if let Some((k, v)) = settings.iter().find(|(k, v)| {
            spec.settings.iter().any(|s| s.name == k && s.kind == SettingKind::Checkbox) && v != "true" && v != "false"
        }) {
            return Err(format!("{}: setting {k} is a checkbox: true or false, not {v:?}", spec.name));
        }
        for (k, v) in settings {
            if let Some(SettingKind::MultiSelect(options)) = spec.settings.iter().find(|s| s.name == k).map(|s| s.kind)
                && !multi_values(v).all(|x| options.iter().any(|(o, _)| *o == x))
            {
                return Err(format!(
                    "{}: setting {k} takes options among {} joined by commas, not {v:?}",
                    spec.name,
                    options.iter().map(|(o, _)| *o).collect::<Vec<_>>().join(", ")
                ));
            }
            if spec.settings.iter().any(|s| s.name == k && s.kind == SettingKind::Number)
                && !v.trim().is_empty()
                && v.trim().parse::<f64>().is_err()
            {
                return Err(format!("{}: setting {k} is a number, not {v:?}", spec.name));
            }
            if let Some(SettingKind::Select(options)) = spec.settings.iter().find(|s| s.name == k).map(|s| s.kind)
                && !options.iter().any(|(o, _)| o == v)
            {
                return Err(format!(
                    "{}: setting {k} takes one of {}, not {v:?}",
                    spec.name,
                    options.iter().map(|(o, _)| *o).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        let missing: Vec<&str> = spec
            .settings
            .iter()
            .filter(|s| {
                s.required && settings.iter().find(|(k, _)| k == s.name).is_none_or(|(_, v)| v.trim().is_empty())
            })
            .map(|s| s.name)
            .collect();
        match missing[..] {
            [] => {}
            [one] => return Err(format!("{}: setting {one} is required", spec.name)),
            _ => return Err(format!("{}: settings {} are required", spec.name, missing.join(", "))),
        }
        let wrong: Vec<String> = spec
            .lengths
            .iter()
            .filter_map(|&(name, lens)| {
                settings.iter().find(|(k, _)| k == name).map(|(_, v)| (name, lens, v.encode_utf16().count()))
            })
            .filter(|&(_, lens, got)| !lens.contains(&got))
            .map(|(name, lens, got)| format!("setting {name} must be {} characters long, not {got}", one_of(lens)))
            .collect();
        if !wrong.is_empty() {
            return Err(format!("{}: {}", spec.name, wrong.join("; ")));
        }
        let get = |name: &str| settings.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str());
        if spec.id == torrentrss::SPEC.id || spec.id == torrentrss::SHOWRSS.id {
            // The feed's full URL, asked as written: trimmed, trailing slashes dropped
            // (Prowlarr's request); one with spaces inside is not a URL (Prowlarr refuses it).
            let feed = base_url.trim().trim_end_matches('/');
            let ok = feed
                .strip_prefix("http://")
                .or_else(|| feed.strip_prefix("https://"))
                .is_some_and(|rest| !rest.starts_with('/') && !rest.is_empty())
                && !feed.contains(char::is_whitespace);
            if !ok {
                return Err(format!("base URL {feed} is not an absolute http or https URL"));
            }
            return torrentrss::TorrentRss::new(feed.to_string(), get).map(|mut t| {
                t.spec = spec;
                Native::TorrentRss(t)
            });
        }
        if spec.id == torrentpotato::SPEC.id {
            // The provider's API URL, asked as written (trimmed; Prowlarr's request).
            let api = base_url.trim();
            let ok = api
                .strip_prefix("http://")
                .or_else(|| api.strip_prefix("https://"))
                .is_some_and(|rest| !rest.starts_with('/') && !rest.is_empty())
                && !api.contains(char::is_whitespace);
            if !ok {
                return Err(format!("base URL {api} is not an absolute http or https URL"));
            }
            return torrentpotato::TorrentPotato::new(api.to_string(), get).map(Native::TorrentPotato);
        }
        let mut base = dredgr_engine::definition::current_link(base_url.trim(), spec.links, spec.legacy).to_string();
        if !base.ends_with('/') {
            base.push('/');
        }
        let scheme_ok = base
            .strip_prefix("http://")
            .or_else(|| base.strip_prefix("https://"))
            .is_some_and(|rest| !rest.starts_with('/') && rest.len() > 1);
        if !scheme_ok {
            return Err(format!("base URL {base} is not an absolute http or https URL"));
        }
        if spec.id == gazellegames::SPEC.id {
            return gazellegames::GazelleGames::new(base, get).map(Native::GazelleGames);
        }
        if spec.id == myanonamouse::SPEC.id {
            return Ok(Native::MyAnonamouse(myanonamouse::MyAnonamouse::new(base, get)));
        }
        if spec.id == headphones::SPEC.id {
            return Ok(Native::Headphones(headphones::Headphones::new(base, get)));
        }
        if spec.id == nzbindex::SPEC.id {
            return Ok(Native::NzbIndex(nzbindex::NzbIndex::new(base, get)));
        }
        if spec.id == shazbat::SPEC.id {
            shazbat::fetch_limit(get(shazbat::FETCH_LIMIT))?;
            return Ok(Native::Shazbat(shazbat::Shazbat::new(base, get)));
        }
        if spec.id == torrentscsv::SPEC.id {
            return Ok(Native::TorrentsCsv(torrentscsv::TorrentsCsv::new(base, get)));
        }
        if spec.id == knaben::SPEC.id {
            return Ok(Native::Knaben(knaben::Knaben::new(base, get)));
        }
        if spec.id == toloka::SPEC.id {
            return Ok(Native::Toloka(toloka::Toloka::new(base, get)));
        }
        if spec.id == rutracker::SPEC.id {
            return Ok(Native::RuTracker(rutracker::RuTracker::new(base, get)));
        }
        if spec.id == anidub::SPEC.id {
            return Ok(Native::Anidub(anidub::Anidub::new(base, get)));
        }
        if spec.id == lostfilm::SPEC.id {
            return lostfilm::LostFilm::new(base, get).map(Native::LostFilm);
        }
        if spec.id == anilibria::SPEC.id {
            return Ok(Native::Anilibria(anilibria::Anilibria::new(base, get)));
        }
        if spec.id == audiobookbay::SPEC.id {
            return Ok(Native::AudioBookBay(audiobookbay::AudioBookBay::new(base)));
        }
        if spec.id == mejortorrent::SPEC.id {
            return Ok(Native::MejorTorrent(mejortorrent::MejorTorrent::new(base, get)));
        }
        if spec.id == dontorrent::SPEC.id {
            return Ok(Native::DonTorrent(dontorrent::DonTorrent::new(base, get)));
        }
        if spec.id == tamilmv::SPEC.id {
            return Ok(Native::TamilMv(tamilmv::TamilMv::new(base, get)));
        }
        if spec.id == subsplease::SPEC.id {
            return Ok(Native::SubsPlease(subsplease::SubsPlease::new(base, get)));
        }
        if spec.id == anidex::SPEC.id {
            return Ok(Native::Anidex(anidex::Anidex::new(base, get)));
        }
        if spec.id == bakabt::SPEC.id {
            return Ok(Native::BakaBt(bakabt::BakaBt::new(base, get)));
        }
        if spec.id == ptp::SPEC.id {
            return Ok(Native::Ptp(ptp::Ptp::new(base, get)));
        }
        if spec.id == btn::SPEC.id {
            return Ok(Native::Btn(btn::Btn::new(base, get)));
        }
        if spec.id == hdbits::SPEC.id {
            return Ok(Native::HdBits(hdbits::HdBits::new(base, get)));
        }
        if spec.id == beyondhd::SPEC.id {
            return Ok(Native::BeyondHd(beyondhd::BeyondHd::new(base, get)));
        }
        if spec.id == filelist::SPEC.id {
            return Ok(Native::FileList(filelist::FileList::new(base, get)));
        }
        if spec.id == iptorrents::SPEC.id {
            return Ok(Native::IpTorrents(iptorrents::IpTorrents::new(base, get)));
        }
        if spec.id == torrentday::SPEC.id {
            return Ok(Native::TorrentDay(torrentday::TorrentDay::new(base, get)));
        }
        if spec.id == animebytes::SPEC.id {
            return Ok(Native::AnimeBytes(animebytes::AnimeBytes::new(base, get)));
        }
        if spec.id == nebulance::SPEC.id {
            return Ok(Native::Nebulance(nebulance::Nebulance::new(base, get)));
        }
        if spec.id == mteamtp::SPEC.id {
            return mteamtp::MTeamTp::new(base, get).map(Native::MTeamTp);
        }
        if spec.id == greatposterwall::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::GreatPosterWall, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == secretcinema::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::SecretCinema, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == dicmusic::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::DicMusic, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == brokenstones::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::BrokenStones, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == desigaane::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::DesiGaane, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == alpharatio::SPEC.id {
            return greatposterwall::GreatPosterWall::new(greatposterwall::Kind::AlphaRatio, base, get)
                .map(Native::GreatPosterWall);
        }
        if spec.id == libble::SPEC.id {
            return Ok(Native::Libble(libble::Libble::new(base, get)));
        }
        if spec.id == hdtorrents::SPEC.id {
            return Ok(Native::HdTorrents(hdtorrents::HdTorrents::new(base, get)));
        }
        if spec.id == speedcd::SPEC.id {
            return Ok(Native::SpeedCd(speedcd::SpeedCd::new(base, get)));
        }
        if spec.id == xspeeds::SPEC.id {
            return Ok(Native::XSpeeds(xspeeds::XSpeeds::new(base, get)));
        }
        if spec.id == torrentbytes::SPEC.id {
            return Ok(Native::TorrentBytes(torrentbytes::TorrentBytes::new(base, get)));
        }
        if spec.id == revolutiontt::SPEC.id {
            return Ok(Native::RevolutionTt(revolutiontt::RevolutionTt::new(base, get)));
        }
        if spec.id == bithdtv::SPEC.id {
            return Ok(Native::BitHdtv(bithdtv::BitHdtv::new(base, get)));
        }
        if spec.id == pixelhd::SPEC.id {
            return Ok(Native::PixelHd(pixelhd::PixelHd::new(base, get)));
        }
        if spec.id == scenehd::SPEC.id {
            return Ok(Native::SceneHd(scenehd::SceneHd::new(base, get)));
        }
        if spec.id == torrentsyndikat::SPEC.id {
            return Ok(Native::TorrentSyndikat(torrentsyndikat::TorrentSyndikat::new(base, get)));
        }
        if let Some(site) = redacted::SITES.iter().find(|s| s.spec.id == spec.id) {
            return redacted::Redacted::new(site, base, get).map(Native::Redacted);
        }
        if spec.id == simurg::SPEC.id {
            return simurg::Simurg::new(base, get).map(Native::Simurg);
        }
        if let Some(member) = speedapp::MEMBERS.iter().find(|m| m.spec.id == spec.id) {
            return Ok(Native::SpeedApp(speedapp::SpeedApp::new(member, base, get)));
        }
        if spec.id == torrentnetwork::SPEC.id {
            return Ok(Native::TorrentNetwork(torrentnetwork::TorrentNetwork::new(base, get)));
        }
        if spec.id == norbits::SPEC.id {
            return Ok(Native::NorBits(norbits::NorBits::new(base, get)));
        }
        if spec.id == immortalseed::SPEC.id {
            return Ok(Native::ImmortalSeed(immortalseed::ImmortalSeed::new(base, get)));
        }
        if spec.id == pretome::SPEC.id {
            return Ok(Native::PreToMe(pretome::PreToMe::new(base, get)));
        }
        if spec.id == uniotaku::SPEC.id {
            return Ok(Native::Uniotaku(uniotaku::Uniotaku::new(base, get)));
        }
        match avistaz::MEMBERS.iter().find(|m| m.spec.id == spec.id) {
            Some(member) => Ok(Native::AvistaZ(avistaz::AvistaZ::new(member, base, get))),
            None => unreachable!("every tracker of TRACKERS is built here"),
        }
    }

    pub fn spec(&self) -> &'static Spec {
        match self {
            Native::Shazbat(_) => &shazbat::SPEC,
            Native::GazelleGames(_) => &gazellegames::SPEC,
            Native::MyAnonamouse(_) => &myanonamouse::SPEC,
            Native::Headphones(_) => &headphones::SPEC,
            Native::NzbIndex(_) => &nzbindex::SPEC,
            Native::TorrentsCsv(_) => &torrentscsv::SPEC,
            Native::Knaben(_) => &knaben::SPEC,
            Native::TorrentPotato(_) => &torrentpotato::SPEC,
            Native::Toloka(_) => &toloka::SPEC,
            Native::RuTracker(_) => &rutracker::SPEC,
            Native::Anidub(_) => &anidub::SPEC,
            Native::LostFilm(_) => &lostfilm::SPEC,
            Native::Anilibria(_) => &anilibria::SPEC,
            Native::AudioBookBay(_) => &audiobookbay::SPEC,
            Native::MejorTorrent(_) => &mejortorrent::SPEC,
            Native::DonTorrent(_) => &dontorrent::SPEC,
            Native::TamilMv(_) => &tamilmv::SPEC,
            Native::SubsPlease(_) => &subsplease::SPEC,
            Native::Anidex(_) => &anidex::SPEC,
            Native::BakaBt(_) => &bakabt::SPEC,
            Native::AvistaZ(t) => &t.member.spec,
            Native::Ptp(_) => &ptp::SPEC,
            Native::Btn(_) => &btn::SPEC,
            Native::HdBits(_) => &hdbits::SPEC,
            Native::BeyondHd(_) => &beyondhd::SPEC,
            Native::FileList(_) => &filelist::SPEC,
            Native::IpTorrents(_) => &iptorrents::SPEC,
            Native::TorrentDay(_) => &torrentday::SPEC,
            Native::AnimeBytes(_) => &animebytes::SPEC,
            Native::TorrentRss(t) => t.spec,
            Native::Nebulance(_) => &nebulance::SPEC,
            Native::MTeamTp(_) => &mteamtp::SPEC,
            Native::GreatPosterWall(t) => t.spec(),
            Native::Redacted(t) => &t.site.spec,
            Native::Simurg(_) => &simurg::SPEC,
            Native::Libble(_) => &libble::SPEC,
            Native::HdTorrents(_) => &hdtorrents::SPEC,
            Native::SpeedCd(_) => &speedcd::SPEC,
            Native::XSpeeds(_) => &xspeeds::SPEC,
            Native::TorrentBytes(_) => &torrentbytes::SPEC,
            Native::RevolutionTt(_) => &revolutiontt::SPEC,
            Native::BitHdtv(_) => &bithdtv::SPEC,
            Native::PixelHd(_) => &pixelhd::SPEC,
            Native::SceneHd(_) => &scenehd::SPEC,
            Native::TorrentSyndikat(_) => &torrentsyndikat::SPEC,
            Native::SpeedApp(t) => &t.member.spec,
            Native::TorrentNetwork(_) => &torrentnetwork::SPEC,
            Native::NorBits(_) => &norbits::SPEC,
            Native::ImmortalSeed(_) => &immortalseed::SPEC,
            Native::PreToMe(_) => &pretome::SPEC,
            Native::Uniotaku(_) => &uniotaku::SPEC,
        }
    }

    /// The caps the tracker answers with (Prowlarr's for it).
    pub fn caps(&self) -> &Caps {
        match self {
            Native::Shazbat(t) => &t.caps,
            Native::GazelleGames(t) => &t.caps,
            Native::MyAnonamouse(t) => &t.caps,
            Native::Headphones(t) => t.caps(),
            Native::NzbIndex(t) => &t.caps,
            Native::TorrentsCsv(t) => &t.caps,
            Native::Knaben(t) => &t.caps,
            Native::TorrentPotato(t) => &t.caps,
            Native::Toloka(t) => &t.caps,
            Native::RuTracker(t) => &t.caps,
            Native::Anidub(t) => &t.caps,
            Native::LostFilm(t) => &t.caps,
            Native::Anilibria(t) => &t.caps,
            Native::AudioBookBay(t) => &t.caps,
            Native::MejorTorrent(t) => &t.caps,
            Native::DonTorrent(t) => &t.caps,
            Native::TamilMv(t) => &t.caps,
            Native::SubsPlease(t) => &t.caps,
            Native::Anidex(t) => &t.caps,
            Native::BakaBt(t) => &t.caps,
            Native::AvistaZ(t) => &t.caps,
            Native::Ptp(t) => &t.caps,
            Native::Btn(t) => &t.caps,
            Native::HdBits(t) => &t.caps,
            Native::BeyondHd(t) => &t.caps,
            Native::FileList(t) => &t.caps,
            Native::IpTorrents(t) => &t.caps,
            Native::TorrentDay(t) => &t.caps,
            Native::AnimeBytes(t) => &t.caps,
            Native::TorrentRss(t) => &t.caps,
            Native::Nebulance(t) => &t.caps,
            Native::MTeamTp(t) => &t.caps,
            Native::GreatPosterWall(t) => &t.caps,
            Native::Redacted(t) => &t.caps,
            Native::Simurg(t) => &t.caps,
            Native::Libble(t) => &t.caps,
            Native::HdTorrents(t) => &t.caps,
            Native::SpeedCd(t) => &t.caps,
            Native::XSpeeds(t) => &t.caps,
            Native::TorrentBytes(t) => &t.caps,
            Native::RevolutionTt(t) => &t.caps,
            Native::BitHdtv(t) => &t.caps,
            Native::PixelHd(t) => &t.caps,
            Native::SceneHd(t) => &t.caps,
            Native::TorrentSyndikat(t) => &t.caps,
            Native::SpeedApp(t) => &t.caps,
            Native::TorrentNetwork(t) => &t.caps,
            Native::NorBits(t) => &t.caps,
            Native::ImmortalSeed(t) => &t.caps,
            Native::PreToMe(t) => &t.caps,
            Native::Uniotaku(t) => &t.caps,
        }
    }

    /// The term the test action searches for where Prowlarr's test sends one: a tracker without
    /// RSS, whose empty search asks nothing (Prowlarr's `TestConnection` then searches `test`);
    /// none: the search an app's RSS check sends.
    pub fn test_term(&self) -> Option<&'static str> {
        match self {
            Native::TorrentsCsv(_) => Some("test"),
            _ => None,
        }
    }

    /// The session as the test action starts it, so that the settings are what is tested
    /// (MyAnonamouse forgets the `mam_id` the site set, observed `cookie-rotated`:
    /// Prowlarr's test sends the setting's); other trackers' unchanged.
    pub fn before_test(&self, session: &mut Session) {
        if let Native::MyAnonamouse(_) = self {
            myanonamouse::forget_cookies(session);
        }
        // GazelleGames asks for the passkey again, as Prowlarr's test does.
        if let Native::GazelleGames(_) = self {
            gazellegames::forget_passkey(session);
        }
    }

    /// The least time between two requests to the site: the tracker's own limit, as Prowlarr's
    /// implementation keeps it.
    pub fn spacing(&self) -> Duration {
        match self {
            Native::Shazbat(_) => shazbat::SPACING,
            Native::GazelleGames(_) => gazellegames::SPACING,
            Native::MyAnonamouse(_) => myanonamouse::SPACING,
            Native::Headphones(_) => headphones::SPACING,
            Native::NzbIndex(_) => nzbindex::SPACING,
            Native::TorrentsCsv(_) => torrentscsv::SPACING,
            Native::Knaben(_) => knaben::SPACING,
            Native::TorrentPotato(_) => torrentpotato::SPACING,
            Native::Toloka(_) => toloka::SPACING,
            Native::RuTracker(_) => rutracker::SPACING,
            Native::Anidub(_) => anidub::SPACING,
            Native::LostFilm(_) => lostfilm::SPACING,
            Native::Anilibria(_) => anilibria::SPACING,
            Native::AudioBookBay(_) => audiobookbay::SPACING,
            Native::MejorTorrent(_) => mejortorrent::SPACING,
            Native::DonTorrent(_) => dontorrent::SPACING,
            Native::TamilMv(_) => tamilmv::SPACING,
            Native::SubsPlease(_) => subsplease::SPACING,
            Native::Anidex(_) => anidex::SPACING,
            Native::BakaBt(_) => bakabt::SPACING,
            Native::AvistaZ(_) => avistaz::SPACING,
            Native::Ptp(_) => ptp::SPACING,
            Native::Btn(_) => btn::SPACING,
            Native::HdBits(_) => hdbits::SPACING,
            Native::BeyondHd(_) => beyondhd::SPACING,
            Native::FileList(_) => filelist::SPACING,
            Native::IpTorrents(_) => iptorrents::SPACING,
            Native::TorrentDay(_) => torrentday::SPACING,
            Native::AnimeBytes(_) => animebytes::SPACING,
            Native::TorrentRss(_) => torrentrss::SPACING,
            Native::Nebulance(_) => nebulance::SPACING,
            Native::MTeamTp(_) => mteamtp::SPACING,
            Native::GreatPosterWall(t) => t.spacing(),
            Native::Redacted(_) => redacted::SPACING,
            Native::Simurg(_) => simurg::SPACING,
            Native::Libble(_) => libble::SPACING,
            Native::HdTorrents(_) => hdtorrents::SPACING,
            Native::SpeedCd(_) => speedcd::SPACING,
            Native::XSpeeds(_) => xspeeds::SPACING,
            Native::TorrentBytes(_) => torrentbytes::SPACING,
            Native::RevolutionTt(_) => revolutiontt::SPACING,
            Native::BitHdtv(_) => bithdtv::SPACING,
            Native::PixelHd(_) => pixelhd::SPACING,
            Native::SceneHd(_) => scenehd::SPACING,
            Native::TorrentSyndikat(_) => torrentsyndikat::SPACING,
            Native::SpeedApp(t) => t.member.spacing,
            Native::TorrentNetwork(_) => torrentnetwork::SPACING,
            Native::NorBits(_) => norbits::SPACING,
            Native::ImmortalSeed(_) => immortalseed::SPACING,
            Native::PreToMe(_) => pretome::SPACING,
            Native::Uniotaku(_) => uniotaku::SPACING,
        }
    }

    /// The base URL, with a trailing slash.
    pub fn base_url(&self) -> &str {
        match self {
            Native::Shazbat(t) => &t.base,
            Native::GazelleGames(t) => &t.base,
            Native::MyAnonamouse(t) => &t.base,
            Native::Headphones(t) => &t.base,
            Native::NzbIndex(t) => &t.base,
            Native::TorrentsCsv(t) => &t.base,
            Native::Knaben(t) => &t.base,
            Native::TorrentPotato(t) => &t.base,
            Native::Toloka(t) => &t.base,
            Native::RuTracker(t) => &t.base,
            Native::Anidub(t) => &t.base,
            Native::LostFilm(t) => &t.base,
            Native::Anilibria(t) => &t.base,
            Native::AudioBookBay(t) => &t.base,
            Native::MejorTorrent(t) => &t.base,
            Native::DonTorrent(t) => &t.base,
            Native::TamilMv(t) => &t.base,
            Native::SubsPlease(t) => &t.base,
            Native::Anidex(t) => &t.base,
            Native::BakaBt(t) => &t.base,
            Native::AvistaZ(t) => &t.base,
            Native::Ptp(t) => &t.base,
            Native::Btn(t) => &t.base,
            Native::HdBits(t) => &t.base,
            Native::BeyondHd(t) => &t.base,
            Native::FileList(t) => &t.base,
            Native::IpTorrents(t) => &t.base,
            Native::TorrentDay(t) => &t.base,
            Native::AnimeBytes(t) => &t.base,
            Native::TorrentRss(t) => &t.base,
            Native::Nebulance(t) => &t.base,
            Native::MTeamTp(t) => &t.base,
            Native::GreatPosterWall(t) => &t.base,
            Native::Redacted(t) => &t.base,
            Native::Simurg(t) => &t.base,
            Native::Libble(t) => &t.base,
            Native::HdTorrents(t) => &t.base,
            Native::SpeedCd(t) => &t.base,
            Native::XSpeeds(t) => &t.base,
            Native::TorrentBytes(t) => &t.base,
            Native::RevolutionTt(t) => &t.base,
            Native::BitHdtv(t) => &t.base,
            Native::PixelHd(t) => &t.base,
            Native::SceneHd(t) => &t.base,
            Native::TorrentSyndikat(t) => &t.base,
            Native::SpeedApp(t) => &t.base,
            Native::TorrentNetwork(t) => &t.base,
            Native::NorBits(t) => &t.base,
            Native::ImmortalSeed(t) => &t.base,
            Native::PreToMe(t) => &t.base,
            Native::Uniotaku(t) => &t.base,
        }
    }

    /// The setting values never written to a log or an error answer (credentials, keys).
    pub fn secrets(&self) -> Vec<&str> {
        match self {
            Native::Shazbat(t) => t.secrets(),
            Native::GazelleGames(t) => t.secrets(),
            Native::MyAnonamouse(t) => t.secrets(),
            Native::Headphones(t) => t.secrets(),
            Native::NzbIndex(t) => t.secrets(),
            Native::TorrentsCsv(t) => t.secrets(),
            Native::Knaben(t) => t.secrets(),
            Native::TorrentPotato(t) => t.secrets(),
            Native::Toloka(t) => t.secrets(),
            Native::RuTracker(t) => t.secrets(),
            Native::Anidub(t) => t.secrets(),
            Native::LostFilm(t) => t.secrets(),
            Native::Anilibria(t) => t.secrets(),
            Native::AudioBookBay(t) => t.secrets(),
            Native::MejorTorrent(t) => t.secrets(),
            Native::DonTorrent(t) => t.secrets(),
            Native::TamilMv(t) => t.secrets(),
            Native::SubsPlease(t) => t.secrets(),
            Native::Anidex(t) => t.secrets(),
            Native::BakaBt(t) => t.secrets(),
            Native::AvistaZ(t) => t.secrets(),
            Native::Ptp(t) => t.secrets(),
            Native::Btn(t) => t.secrets(),
            Native::HdBits(t) => t.secrets(),
            Native::BeyondHd(t) => t.secrets(),
            Native::FileList(t) => t.secrets(),
            Native::IpTorrents(t) => t.secrets(),
            Native::TorrentDay(t) => t.secrets(),
            Native::AnimeBytes(t) => t.secrets(),
            Native::TorrentRss(t) => t.secrets(),
            Native::Nebulance(t) => t.secrets(),
            Native::MTeamTp(t) => t.secrets(),
            Native::GreatPosterWall(t) => t.secrets(),
            Native::Redacted(t) => t.secrets(),
            Native::Simurg(t) => t.secrets(),
            Native::Libble(t) => t.secrets(),
            Native::HdTorrents(t) => t.secrets(),
            Native::SpeedCd(t) => t.secrets(),
            Native::XSpeeds(t) => t.secrets(),
            Native::TorrentBytes(t) => t.secrets(),
            Native::RevolutionTt(t) => t.secrets(),
            Native::BitHdtv(t) => t.secrets(),
            Native::PixelHd(t) => t.secrets(),
            Native::SceneHd(t) => t.secrets(),
            Native::TorrentSyndikat(t) => t.secrets(),
            Native::SpeedApp(t) => t.secrets(),
            Native::TorrentNetwork(t) => t.secrets(),
            Native::NorBits(t) => t.secrets(),
            Native::ImmortalSeed(t) => t.secrets(),
            Native::PreToMe(t) => t.secrets(),
            Native::Uniotaku(t) => t.secrets(),
        }
    }

    /// Start a search on `session` (the indexer's, which a login changes).
    pub fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> NativeRun<'a> {
        match self {
            Native::Shazbat(t) => NativeRun(Inner::Shazbat(t.search(session, query, clock))),
            Native::GazelleGames(t) => NativeRun(Inner::GazelleGames(t.search(session, query, clock))),
            Native::MyAnonamouse(t) => NativeRun(Inner::MyAnonamouse(t.search(session, query, clock))),
            Native::Headphones(t) => NativeRun(Inner::Headphones(t.search(query, clock), session)),
            Native::NzbIndex(t) => NativeRun(Inner::NzbIndex(t.search(query, clock), session)),
            Native::TorrentsCsv(t) => NativeRun(Inner::TorrentsCsv(t.search(query, clock), session)),
            Native::Knaben(t) => NativeRun(Inner::Knaben(t.search(query, clock), session)),
            Native::TorrentPotato(t) => NativeRun(Inner::TorrentPotato(t.search(query, clock), session)),
            Native::Toloka(t) => NativeRun(Inner::Toloka(t.search(session, query, clock))),
            Native::RuTracker(t) => NativeRun(Inner::RuTracker(t.search(session, query, clock))),
            Native::Anidub(t) => NativeRun(Inner::Anidub(t.search(session, query, clock))),
            Native::LostFilm(t) => NativeRun(Inner::LostFilm(t.search(session, query, clock))),
            Native::Anilibria(t) => NativeRun(Inner::Anilibria(t.search(query, clock), session)),
            Native::AudioBookBay(t) => NativeRun(Inner::AudioBookBay(t.search(query, clock), session)),
            Native::MejorTorrent(t) => NativeRun(Inner::MejorTorrent(t.search(query, clock), session)),
            Native::DonTorrent(t) => NativeRun(Inner::DonTorrent(t.search(query, clock), session)),
            Native::TamilMv(t) => NativeRun(Inner::TamilMv(t.search(query, clock), session)),
            Native::SubsPlease(t) => NativeRun(Inner::SubsPlease(t.search(query, clock), session)),
            Native::Anidex(t) => NativeRun(Inner::Anidex(t.search(query, clock), session)),
            Native::BakaBt(t) => NativeRun(Inner::BakaBt(t.search(session, query, clock))),
            Native::AvistaZ(t) => NativeRun(Inner::AvistaZ(t.search(session, query, clock))),
            Native::Ptp(t) => NativeRun(Inner::Ptp(t.search(query, clock), session)),
            Native::Btn(t) => NativeRun(Inner::Btn(t.search(query), session)),
            Native::HdBits(t) => NativeRun(Inner::HdBits(t.search(query, clock), session)),
            Native::BeyondHd(t) => NativeRun(Inner::BeyondHd(t.search(query), session)),
            Native::FileList(t) => NativeRun(Inner::FileList(t.search(query), session)),
            Native::IpTorrents(t) => NativeRun(Inner::IpTorrents(t.search(query, clock), session)),
            Native::TorrentDay(t) => NativeRun(Inner::TorrentDay(t.search(query), session)),
            Native::AnimeBytes(t) => NativeRun(Inner::AnimeBytes(t.search(query, clock), session)),
            Native::TorrentRss(t) => NativeRun(Inner::TorrentRss(t.search(query, clock), session)),
            Native::Nebulance(t) => NativeRun(Inner::Nebulance(t.search(query), session)),
            Native::MTeamTp(t) => NativeRun(Inner::MTeamTp(t.search(query, clock), session)),
            Native::GreatPosterWall(t) => NativeRun(Inner::GreatPosterWall(t.search(session, query, clock))),
            Native::Redacted(t) => NativeRun(Inner::Redacted(t.search(query, clock), session)),
            Native::Simurg(t) => NativeRun(Inner::Simurg(t.search(query, clock), session)),
            Native::Libble(t) => NativeRun(Inner::Libble(t.search(session, query, clock))),
            Native::HdTorrents(t) => NativeRun(Inner::HdTorrents(t.search(session, query, clock))),
            Native::SpeedCd(t) => NativeRun(Inner::SpeedCd(t.search(session, query, clock))),
            Native::XSpeeds(t) => NativeRun(Inner::XSpeeds(t.search(session, query, clock))),
            Native::TorrentBytes(t) => NativeRun(Inner::TorrentBytes(t.search(session, query, clock))),
            Native::RevolutionTt(t) => NativeRun(Inner::RevolutionTt(t.search(session, query, clock))),
            Native::BitHdtv(t) => NativeRun(Inner::BitHdtv(t.search(query, clock), session)),
            Native::PixelHd(t) => NativeRun(Inner::PixelHd(t.search(query, clock), session)),
            Native::SceneHd(t) => NativeRun(Inner::SceneHd(t.search(query, clock), session)),
            Native::TorrentSyndikat(t) => NativeRun(Inner::TorrentSyndikat(t.search(query), session)),
            Native::SpeedApp(t) => NativeRun(Inner::SpeedApp(t.search(session, query, clock))),
            Native::TorrentNetwork(t) => NativeRun(Inner::TorrentNetwork(t.search(session, query, clock))),
            Native::NorBits(t) => NativeRun(Inner::NorBits(t.search(session, query, clock))),
            Native::ImmortalSeed(t) => NativeRun(Inner::ImmortalSeed(t.search(session, query, clock))),
            Native::PreToMe(t) => NativeRun(Inner::PreToMe(t.search(session, query, clock))),
            Native::Uniotaku(t) => NativeRun(Inner::Uniotaku(t.search(session, query, clock))),
        }
    }

    /// Whether the tracker's login can meet a captcha it shows for the user to answer
    /// ([`Native::captcha`]).
    pub fn takes_captcha(&self) -> bool {
        matches!(self, Native::LostFilm(_))
    }

    /// Fetch the login page and the captcha it shows now, kept in `session` for the next login
    /// to send with its answer; none for a tracker whose login shows none
    /// ([`Native::takes_captcha`]).
    pub fn captcha<'a>(&'a self, session: &'a mut Session, clock: Clock<'a>) -> Option<NativeRun<'a>> {
        match self {
            Native::LostFilm(t) => Some(NativeRun(Inner::LostFilm(t.captcha(session, clock)))),
            _ => None,
        }
    }

    /// Start a grab of `link` on `session`, for a tracker whose files need its session (AnimeZ's
    /// token); none for one whose files are fetched as linked (the caller does that).
    pub fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<NativeRun<'a>> {
        match self {
            // Files at `load_torrent?` with the session's cookies (observed `rows`).
            Native::Shazbat(t) => Some(NativeRun(Inner::ShazbatGrab(t.grab(session, link)))),
            // The app is sent to the nzb's link (the server's redirect, observed `rows`).
            // Files at `tor/download.php?tid=` with the `mam_id` (observed `rows`, `cookie-rotated`).
            // The passkey asked first when none is kept, the file without the key (observed `rows`).
            Native::GazelleGames(t) => Some(NativeRun(Inner::GazelleGamesGrab(t.grab(session, link)))),
            Native::MyAnonamouse(t) => Some(NativeRun(Inner::MyAnonamouseGrab(t.grab(session, link), session))),
            // The app is sent to the enclosure's link (the server's redirect, observed `rows`,
            // `grab-*`).
            Native::Headphones(_) => None,
            Native::NzbIndex(_) => None,
            // Magnets only.
            Native::TorrentsCsv(_) => None,
            // Files and magnets as linked, no session (observed `rows`).
            Native::Knaben(_) => None,
            Native::TorrentPotato(_) => None,
            // Files at `engine/download.php` with the session's cookies (observed `rows`).
            Native::Toloka(t) => Some(NativeRun(Inner::TolokaGrab(t.grab(session, link)))),
            Native::RuTracker(t) => Some(NativeRun(Inner::RuTrackerGrab(t.grab(session, link)))),
            Native::Anidub(t) => Some(NativeRun(Inner::AnidubGrab(t.grab(session, link)))),
            // The file host's link, which carries its own key: fetched as it is.
            Native::LostFilm(_) => None,
            // Magnets only.
            Native::Anilibria(_) => None,
            // The post's page, read for its info hash: a magnet (no session).
            Native::AudioBookBay(t) => Some(NativeRun(Inner::AudioBookBayGrab(t.grab(link), session))),
            // The download link; a music release's is its page, read for the file's link.
            Native::MejorTorrent(t) => Some(NativeRun(Inner::MejorTorrentGrab(t.grab(link), session))),
            // A proof of work solved for the download's address, then the file.
            Native::DonTorrent(t) => Some(NativeRun(Inner::DonTorrentGrab(t.grab(link), session))),
            // The attachment's link as it is, no session.
            Native::TamilMv(_) => None,
            Native::SubsPlease(_) => None,
            // Files at the `/dl/` link, no session (observed `rows`); a magnet as it is.
            Native::Anidex(_) => None,
            // The release's page with the session, then its file (observed `rows`).
            Native::BakaBt(t) => Some(NativeRun(Inner::BakaBtGrab(t.grab(session, link)))),
            Native::AvistaZ(t) if t.files_need_token() => Some(NativeRun(Inner::AvistaZGrab(t.grab(session, link)))),
            Native::AvistaZ(_) => None,
            Native::Ptp(t) => Some(NativeRun(Inner::PtpGrab(t.grab(link), session))),
            // Files at the torrent's link, the passkey in it (observed: no header).
            Native::Btn(_) => None,
            // Files at the link, the passkey in it (observed `rows`: no header).
            Native::HdBits(_) => None,
            // Files at the torrent's `download_url`, the RSS key in it (observed `rows`: no
            // header).
            Native::BeyondHd(_) => None,
            // Files at `download.php`, the passkey in the link (observed `rows`: no header).
            Native::FileList(_) => None,
            // Files with the cookie (observed `rows`).
            Native::IpTorrents(t) => Some(NativeRun(Inner::IpTorrentsGrab(t.grab(link), session))),
            // Files with the cookie (observed `rows`), as IPTorrents'.
            Native::TorrentDay(t) => Some(NativeRun(Inner::TorrentDayGrab(t.grab(link), session))),
            // Files at the torrent's `Link`, the passkey in it (observed `rows`: no header).
            Native::AnimeBytes(_) => None,
            // Files at the feed's links; with the cookie where it is set and the file is on the
            // feed's own host (observed `cookie`: Prowlarr sends it with the file).
            Native::TorrentRss(t) => t.grab(link).map(|run| NativeRun(Inner::TorrentRssGrab(run, session))),
            // Files at the torrent's `download` link, the key in it (observed `rows`, `key-spaces`:
            // no header, no cookie).
            Native::Nebulance(_) => None,
            // The token first, then the file it names (observed `rows`).
            Native::MTeamTp(t) => Some(NativeRun(Inner::MTeamTpGrab(t.grab(link), session))),
            // Files with the session's cookies (observed `rows`, `cookie`).
            Native::GreatPosterWall(t) => Some(NativeRun(Inner::GreatPosterWallGrab(t.grab(session, link)))),
            // Files with the key (observed `rows`, `grab-redirect`).
            Native::Redacted(t) => Some(NativeRun(Inner::RedactedGrab(t.grab(link), session))),
            Native::Simurg(t) => Some(NativeRun(Inner::SimurgGrab(t.grab(link), session))),
            // Files with the session's cookies (observed `rows`, `login`).
            Native::Libble(t) => Some(NativeRun(Inner::LibbleGrab(t.grab(session, link)))),
            Native::HdTorrents(t) => Some(NativeRun(Inner::HdTorrentsGrab(t.grab(session, link)))),
            Native::SpeedCd(t) => Some(NativeRun(Inner::SpeedCdGrab(t.grab(session, link)))),
            Native::XSpeeds(t) => Some(NativeRun(Inner::XSpeedsGrab(t.grab(session, link)))),
            Native::TorrentBytes(t) => Some(NativeRun(Inner::TorrentBytesGrab(t.grab(session, link)))),
            Native::RevolutionTt(t) => Some(NativeRun(Inner::RevolutionTtGrab(t.grab(session, link)))),
            Native::BitHdtv(t) => Some(NativeRun(Inner::BitHdtvGrab(t.grab(link), session))),
            Native::PixelHd(t) => Some(NativeRun(Inner::PixelHdGrab(t.grab(link), session))),
            Native::SceneHd(_) => None,
            Native::TorrentSyndikat(_) => None,
            Native::SpeedApp(t) => Some(NativeRun(Inner::SpeedAppGrab(t.grab(session, link)))),
            Native::TorrentNetwork(t) => Some(NativeRun(Inner::TorrentNetworkGrab(t.grab(session, link)))),
            Native::NorBits(t) => Some(NativeRun(Inner::NorBitsGrab(t.grab(session, link)))),
            Native::ImmortalSeed(t) => Some(NativeRun(Inner::ImmortalSeedGrab(t.grab(session, link)))),
            Native::PreToMe(t) => Some(NativeRun(Inner::PreToMeGrab(t.grab(session, link)))),
            Native::Uniotaku(t) => Some(NativeRun(Inner::UniotakuGrab(t.grab(session, link)))),
        }
    }
}

/// A native tracker's search or grab in progress; driven as a definition's ([`Run`]).
pub struct NativeRun<'a>(pub(crate) Inner<'a>);

pub(crate) enum Inner<'a> {
    /// A Shazbat search (logs in with a form) or grab.
    Shazbat(shazbat::SearchRun<'a>),
    ShazbatGrab(shazbat::GrabRun<'a>),
    /// A TorrentsCSV search (a public API: no login).
    /// A GazelleGames search or grab (no login: the key in a header, the passkey kept in the
    /// session).
    GazelleGames(gazellegames::SearchRun<'a>),
    GazelleGamesGrab(gazellegames::GrabRun<'a>),
    /// A MyAnonamouse search (no login: the `mam_id` kept in the session) or grab.
    MyAnonamouse(myanonamouse::SearchRun<'a>),
    MyAnonamouseGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// A Headphones VIP search (no login: Basic credentials).
    Headphones(headphones::SearchRun<'a>, &'a mut Session),
    NzbIndex(nzbindex::SearchRun<'a>, &'a mut Session),
    TorrentsCsv(torrentscsv::SearchRun<'a>, &'a mut Session),
    /// A Knaben search (a public API: no login).
    Knaben(knaben::SearchRun<'a>, &'a mut Session),
    TorrentPotato(torrentpotato::SearchRun<'a>, &'a mut Session),
    /// A Toloka search (logs in with a form) or grab.
    Toloka(toloka::SearchRun<'a>),
    TolokaGrab(toloka::GrabRun<'a>),
    /// A RuTracker search (logs in with a form) or grab.
    RuTracker(rutracker::SearchRun<'a>),
    RuTrackerGrab(rutracker::GrabRun<'a>),
    /// An Anidub search (logs in with a form) or grab.
    Anidub(anidub::SearchRun<'a>),
    AnidubGrab(anidub::GrabRun<'a>),
    /// A LostFilm search (logs in with the site's JSON form).
    LostFilm(lostfilm::SearchRun<'a>),
    /// An Anilibria search (a public site: no login).
    Anilibria(anilibria::SearchRun<'a>, &'a mut Session),
    /// An AudioBook Bay search or grab (a public site: no login).
    AudioBookBay(audiobookbay::SearchRun<'a>, &'a mut Session),
    AudioBookBayGrab(audiobookbay::GrabRun, &'a mut Session),
    /// A MejorTorrent search or grab (a public site: no login).
    MejorTorrent(mejortorrent::SearchRun<'a>, &'a mut Session),
    MejorTorrentGrab(mejortorrent::GrabRun, &'a mut Session),
    /// A DonTorrent search or grab (a public site: no login).
    DonTorrent(dontorrent::SearchRun<'a>, &'a mut Session),
    DonTorrentGrab(dontorrent::GrabRun, &'a mut Session),
    /// A 1TamilMV search (a public site: no login).
    TamilMv(tamilmv::SearchRun<'a>, &'a mut Session),
    /// A SubsPlease search (a public site: no login).
    SubsPlease(subsplease::SearchRun<'a>, &'a mut Session),
    /// An Anidex search (a public site: no login).
    Anidex(anidex::SearchRun<'a>, &'a mut Session),
    /// A BakaBT search (logs in with a form) or grab.
    BakaBt(bakabt::SearchRun<'a>),
    BakaBtGrab(bakabt::GrabRun<'a>),
    AvistaZ(avistaz::SearchRun<'a>),
    AvistaZGrab(avistaz::GrabRun<'a>),
    /// A PassThePopcorn search or grab, with the indexer's session left as it is (no login).
    Ptp(ptp::SearchRun<'a>, &'a mut Session),
    PtpGrab(ptp::GrabRun<'a>, &'a mut Session),
    /// A BroadcasTheNet search (no login).
    Btn(btn::SearchRun<'a>, &'a mut Session),
    /// An HDBits search (no login).
    HdBits(hdbits::SearchRun<'a>, &'a mut Session),
    /// A BeyondHD search (no login).
    BeyondHd(beyondhd::SearchRun<'a>, &'a mut Session),
    /// A FileList search (no login).
    FileList(filelist::SearchRun<'a>, &'a mut Session),
    /// An IPTorrents search (no login: the user's cookie).
    IpTorrents(iptorrents::SearchRun<'a>, &'a mut Session),
    IpTorrentsGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// A TorrentDay search or grab (no login: the user's cookie).
    TorrentDay(torrentday::SearchRun<'a>, &'a mut Session),
    TorrentDayGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// An AnimeBytes search (no login: the passkey in the address).
    AnimeBytes(animebytes::SearchRun<'a>, &'a mut Session),
    /// A Torrent RSS Feed's search (no login: the user's cookie).
    TorrentRss(torrentrss::SearchRun<'a>, &'a mut Session),
    /// A Torrent RSS Feed's file fetched with the user's cookie.
    TorrentRssGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// A Nebulance search (no login: the API key in the address).
    Nebulance(nebulance::SearchRun<'a>, &'a mut Session),
    /// An M-Team - TP search or grab (no login: the API key in a header).
    MTeamTp(mteamtp::SearchRun<'a>, &'a mut Session),
    MTeamTpGrab(mteamtp::GrabRun<'a>, &'a mut Session),
    /// A GreatPosterWall search (logs in with a form, or the user's cookie) or grab.
    GreatPosterWall(greatposterwall::SearchRun<'a>),
    GreatPosterWallGrab(greatposterwall::GrabRun<'a>),
    /// A Redacted or Orpheus search or grab (no login: the API key in a header).
    Redacted(redacted::SearchRun<'a>, &'a mut Session),
    RedactedGrab(redacted::GrabRun<'a>, &'a mut Session),
    /// A Simurg search or grab (no login: the API key in a header).
    Simurg(simurg::SearchRun<'a>, &'a mut Session),
    SimurgGrab(simurg::GrabRun<'a>, &'a mut Session),
    /// A Libble search (logs in with a form) or grab.
    Libble(libble::SearchRun<'a>),
    LibbleGrab(libble::GrabRun<'a>),
    /// An HD-Torrents search (logs in with a form) or grab.
    HdTorrents(hdtorrents::SearchRun<'a>),
    HdTorrentsGrab(hdtorrents::GrabRun<'a>),
    SpeedCd(speedcd::SearchRun<'a>),
    SpeedCdGrab(speedcd::GrabRun<'a>),
    XSpeeds(xspeeds::SearchRun<'a>),
    XSpeedsGrab(xspeeds::GrabRun<'a>),
    TorrentBytes(torrentbytes::SearchRun<'a>),
    TorrentBytesGrab(xspeeds::GrabRun<'a>),
    RevolutionTt(revolutiontt::SearchRun<'a>),
    RevolutionTtGrab(xspeeds::GrabRun<'a>),
    /// A BitHDTV search or grab (no login: the user's cookie).
    BitHdtv(bithdtv::SearchRun<'a>, &'a mut Session),
    BitHdtvGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// A PiXELHD search or grab (no login: the user's cookie and agent).
    PixelHd(pixelhd::SearchRun<'a>, &'a mut Session),
    PixelHdGrab(iptorrents::GrabRun<'a>, &'a mut Session),
    /// A SceneHD search (no login: the passkey in the query).
    SceneHd(scenehd::SearchRun<'a>, &'a mut Session),
    TorrentSyndikat(torrentsyndikat::SearchRun<'a>, &'a mut Session),
    SpeedApp(speedapp::SearchRun<'a>),
    SpeedAppGrab(speedapp::GrabRun<'a>),
    /// A Torrent Network search or grab (the login when due).
    TorrentNetwork(torrentnetwork::SearchRun<'a>),
    TorrentNetworkGrab(torrentnetwork::GrabRun<'a>),
    NorBits(norbits::SearchRun<'a>),
    NorBitsGrab(xspeeds::GrabRun<'a>),
    ImmortalSeed(immortalseed::SearchRun<'a>),
    ImmortalSeedGrab(xspeeds::GrabRun<'a>),
    PreToMe(pretome::SearchRun<'a>),
    PreToMeGrab(xspeeds::GrabRun<'a>),
    Uniotaku(uniotaku::SearchRun<'a>),
    UniotakuGrab(uniotaku::GrabRun<'a>),
}

impl NativeRun<'_> {
    /// Why Prowlarr would refuse to add the indexer, from the answer the search just read (a
    /// Torrent RSS Feed's checks of its feed): for the test before an add; none for every
    /// other tracker.
    pub fn refusal(&self) -> Option<&str> {
        match &self.0 {
            Inner::TorrentRss(r, _) => r.refusal(),
            _ => None,
        }
    }

    /// The tracker's name, for messages.
    fn name(&self) -> &'static str {
        match self.0 {
            Inner::Shazbat(_) | Inner::ShazbatGrab(_) => "Shazbat",
            Inner::GazelleGames(_) | Inner::GazelleGamesGrab(_) => "GazelleGames",
            Inner::MyAnonamouse(_) | Inner::MyAnonamouseGrab(..) => "MyAnonamouse",
            Inner::Headphones(..) => "Headphones VIP",
            Inner::NzbIndex(..) => "NZBIndex",
            Inner::TorrentsCsv(..) => "TorrentsCSV",
            Inner::Knaben(..) => "Knaben",
            Inner::TorrentPotato(..) => "TorrentPotato",
            Inner::Toloka(_) | Inner::TolokaGrab(_) => "Toloka.to",
            Inner::RuTracker(_) | Inner::RuTrackerGrab(_) => "RuTracker.org",
            Inner::Anidub(_) | Inner::AnidubGrab(_) => "Anidub",
            Inner::LostFilm(_) => "LostFilm",
            Inner::Anilibria(..) => "Anilibria",
            Inner::AudioBookBay(..) | Inner::AudioBookBayGrab(..) => "AudioBook Bay",
            Inner::MejorTorrent(..) | Inner::MejorTorrentGrab(..) => "MejorTorrent",
            Inner::DonTorrent(..) | Inner::DonTorrentGrab(..) => "DonTorrent",
            Inner::TamilMv(..) => "1TamilMV",
            Inner::SubsPlease(..) => "SubsPlease",
            Inner::Anidex(..) => "Anidex",
            Inner::BakaBt(_) | Inner::BakaBtGrab(_) => "BakaBT",
            Inner::AvistaZ(_) | Inner::AvistaZGrab(_) => "AvistaZ",
            Inner::Ptp(..) | Inner::PtpGrab(..) => "PassThePopcorn",
            Inner::Btn(..) => "BroadcasTheNet",
            Inner::HdBits(..) => "HDBits",
            Inner::BeyondHd(..) => "BeyondHD",
            Inner::FileList(..) => "FileList.io",
            Inner::IpTorrents(..) | Inner::IpTorrentsGrab(..) => "IPTorrents",
            Inner::TorrentDay(..) | Inner::TorrentDayGrab(..) => "TorrentDay",
            Inner::AnimeBytes(..) => "AnimeBytes",
            Inner::TorrentRss(..) | Inner::TorrentRssGrab(..) => "Torrent RSS Feed",
            Inner::Nebulance(..) => "Nebulance",
            Inner::MTeamTp(..) | Inner::MTeamTpGrab(..) => "M-Team - TP",
            Inner::GreatPosterWall(ref r) => r.name(),
            Inner::GreatPosterWallGrab(ref r) => r.name(),
            Inner::Redacted(ref r, _) => r.name(),
            Inner::RedactedGrab(ref r, _) => r.name(),
            Inner::Simurg(..) | Inner::SimurgGrab(..) => "Simurg",
            Inner::Libble(_) | Inner::LibbleGrab(_) => "Libble",
            Inner::HdTorrents(_) | Inner::HdTorrentsGrab(_) => "HD-Torrents",
            Inner::SpeedCd(_) | Inner::SpeedCdGrab(_) => "Speed.CD",
            Inner::XSpeeds(_) | Inner::XSpeedsGrab(_) => "XSpeeds",
            Inner::TorrentBytes(_) | Inner::TorrentBytesGrab(_) => "Torrent Bytes",
            Inner::RevolutionTt(_) | Inner::RevolutionTtGrab(_) => "RevolutionTT",
            Inner::BitHdtv(..) | Inner::BitHdtvGrab(..) => "BitHDTV",
            Inner::PixelHd(..) | Inner::PixelHdGrab(..) => "PiXELHD",
            Inner::SceneHd(..) => "SceneHD",
            Inner::TorrentSyndikat(..) => "TorrentSyndikat",
            Inner::SpeedApp(_) | Inner::SpeedAppGrab(_) => "SpeedApp",
            Inner::TorrentNetwork(_) | Inner::TorrentNetworkGrab(_) => "TorrentNetwork",
            Inner::NorBits(_) | Inner::NorBitsGrab(_) => "NorBits",
            Inner::ImmortalSeed(_) | Inner::ImmortalSeedGrab(_) => "ImmortalSeed",
            Inner::PreToMe(_) | Inner::PreToMeGrab(_) => "PreToMe",
            Inner::Uniotaku(_) | Inner::UniotakuGrab(_) => "UniOtaku",
        }
    }
}

/// Lengths as a validator names them: `32`, `32 or 48`, `32, 48 or 56`.
fn one_of(lens: &[usize]) -> String {
    match lens {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")),
    }
}

/// A multi-select's values: the text split at commas, empty parts dropped.
pub fn multi_values(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|x| !x.is_empty())
}

/// The same call on whichever run it is.
macro_rules! each {
    ($inner:expr, $r:ident => $call:expr) => {
        match $inner {
            Inner::Shazbat($r) => $call,
            Inner::ShazbatGrab($r) => $call,
            Inner::GazelleGames($r) => $call,
            Inner::GazelleGamesGrab($r) => $call,
            Inner::MyAnonamouse($r) => $call,
            Inner::MyAnonamouseGrab($r, _) => $call,
            Inner::Headphones($r, _) => $call,
            Inner::NzbIndex($r, _) => $call,
            Inner::TorrentsCsv($r, _) => $call,
            Inner::Knaben($r, _) => $call,
            Inner::TorrentPotato($r, _) => $call,
            Inner::Toloka($r) => $call,
            Inner::RuTracker($r) => $call,
            Inner::Anidub($r) => $call,
            Inner::TolokaGrab($r) => $call,
            Inner::RuTrackerGrab($r) => $call,
            Inner::AnidubGrab($r) => $call,
            Inner::LostFilm($r) => $call,
            Inner::Anilibria($r, _) => $call,
            Inner::AudioBookBay($r, _) => $call,
            Inner::AudioBookBayGrab($r, _) => $call,
            Inner::MejorTorrent($r, _) => $call,
            Inner::MejorTorrentGrab($r, _) => $call,
            Inner::DonTorrent($r, _) => $call,
            Inner::DonTorrentGrab($r, _) => $call,
            Inner::TamilMv($r, _) => $call,
            Inner::SubsPlease($r, _) => $call,
            Inner::Anidex($r, _) => $call,
            Inner::BakaBt($r) => $call,
            Inner::BakaBtGrab($r) => $call,
            Inner::AvistaZ($r) => $call,
            Inner::AvistaZGrab($r) => $call,
            Inner::Ptp($r, _) => $call,
            Inner::PtpGrab($r, _) => $call,
            Inner::Btn($r, _) => $call,
            Inner::HdBits($r, _) => $call,
            Inner::BeyondHd($r, _) => $call,
            Inner::FileList($r, _) => $call,
            Inner::IpTorrents($r, _) => $call,
            Inner::IpTorrentsGrab($r, _) => $call,
            Inner::TorrentDay($r, _) => $call,
            Inner::TorrentDayGrab($r, _) => $call,
            Inner::AnimeBytes($r, _) => $call,
            Inner::TorrentRss($r, _) => $call,
            Inner::TorrentRssGrab($r, _) => $call,
            Inner::Nebulance($r, _) => $call,
            Inner::MTeamTp($r, _) => $call,
            Inner::MTeamTpGrab($r, _) => $call,
            Inner::GreatPosterWall($r) => $call,
            Inner::GreatPosterWallGrab($r) => $call,
            Inner::Redacted($r, _) => $call,
            Inner::RedactedGrab($r, _) => $call,
            Inner::Simurg($r, _) => $call,
            Inner::SimurgGrab($r, _) => $call,
            Inner::Libble($r) => $call,
            Inner::LibbleGrab($r) => $call,
            Inner::HdTorrents($r) => $call,
            Inner::HdTorrentsGrab($r) => $call,
            Inner::SpeedCd($r) => $call,
            Inner::SpeedCdGrab($r) => $call,
            Inner::XSpeeds($r) => $call,
            Inner::XSpeedsGrab($r) => $call,
            Inner::TorrentBytes($r) => $call,
            Inner::TorrentBytesGrab($r) => $call,
            Inner::RevolutionTt($r) => $call,
            Inner::RevolutionTtGrab($r) => $call,
            Inner::BitHdtv($r, _) => $call,
            Inner::BitHdtvGrab($r, _) => $call,
            Inner::PixelHd($r, _) => $call,
            Inner::PixelHdGrab($r, _) => $call,
            Inner::SceneHd($r, _) => $call,
            Inner::TorrentSyndikat($r, _) => $call,
            Inner::SpeedApp($r) => $call,
            Inner::SpeedAppGrab($r) => $call,
            Inner::TorrentNetwork($r) => $call,
            Inner::TorrentNetworkGrab($r) => $call,
            Inner::NorBits($r) => $call,
            Inner::NorBitsGrab($r) => $call,
            Inner::ImmortalSeed($r) => $call,
            Inner::ImmortalSeedGrab($r) => $call,
            Inner::PreToMe($r) => $call,
            Inner::PreToMeGrab($r) => $call,
            Inner::Uniotaku($r) => $call,
            Inner::UniotakuGrab($r) => $call,
        }
    };
}

impl Run for NativeRun<'_> {
    fn step(&mut self) -> Step {
        each!(&mut self.0, r => r.step())
    }
    fn feed(&mut self, response: Response) {
        each!(&mut self.0, r => r.feed(response))
    }
    fn alongside(&mut self) -> Vec<dredgr_engine::search::Request> {
        match &mut self.0 {
            Inner::TamilMv(r, _) => r.alongside(),
            Inner::Anilibria(r, _) => r.alongside(),
            _ => Vec::new(),
        }
    }
    fn alongside_spacing(&self) -> std::time::Duration {
        match &self.0 {
            Inner::TamilMv(..) => tamilmv::SPACING,
            Inner::Anilibria(..) => anilibria::SPACING,
            _ => std::time::Duration::ZERO,
        }
    }
    fn login_due(&self) -> bool {
        match &self.0 {
            Inner::Shazbat(r) => r.login_due(),
            Inner::ShazbatGrab(..) => false,
            Inner::GazelleGames(_) | Inner::GazelleGamesGrab(_) => false,
            Inner::MyAnonamouse(_) | Inner::MyAnonamouseGrab(..) => false,
            Inner::Headphones(..) => false,
            Inner::NzbIndex(..) => false,
            Inner::TorrentsCsv(..) => false,
            Inner::Knaben(..) => false,
            Inner::TorrentPotato(..) => false,
            Inner::Toloka(r) => r.login_due(),
            Inner::RuTracker(r) => r.login_due(),
            Inner::Anidub(r) => r.login_due(),
            Inner::LostFilm(r) => r.login_due(),
            Inner::TolokaGrab(..) => false,
            Inner::RuTrackerGrab(..) => false,
            Inner::AnidubGrab(..) => false,
            Inner::Anilibria(..)
            | Inner::AudioBookBay(..)
            | Inner::AudioBookBayGrab(..)
            | Inner::MejorTorrent(..)
            | Inner::MejorTorrentGrab(..)
            | Inner::DonTorrent(..)
            | Inner::DonTorrentGrab(..)
            | Inner::TamilMv(..) => false,
            Inner::SubsPlease(..) => false,
            Inner::Anidex(..) => false,
            Inner::BakaBt(r) => r.login_due(),
            Inner::BakaBtGrab(..) => false,
            Inner::AvistaZ(r) => r.login_due(),
            Inner::AvistaZGrab(r) => r.login_due(),
            Inner::GreatPosterWall(r) => r.login_due(),
            Inner::GreatPosterWallGrab(r) => r.login_due(),
            Inner::Libble(r) => r.login_due(),
            Inner::HdTorrents(r) => r.login_due(),
            Inner::SpeedCd(r) => r.login_due(),
            Inner::XSpeeds(r) => r.login_due(),
            Inner::TorrentBytes(r) => r.login_due(),
            Inner::RevolutionTt(r) => r.login_due(),
            Inner::SpeedApp(r) => r.login_due(),
            Inner::SpeedAppGrab(r) => r.login_due(),
            Inner::TorrentNetwork(r) => r.login_due(),
            Inner::TorrentNetworkGrab(r) => r.login_due(),
            Inner::NorBits(r) => r.login_due(),
            Inner::ImmortalSeed(r) => r.login_due(),
            Inner::PreToMe(r) => r.login_due(),
            Inner::Uniotaku(r) => r.login_due(),
            Inner::Ptp(..)
            | Inner::PtpGrab(..)
            | Inner::Btn(..)
            | Inner::HdBits(..)
            | Inner::BeyondHd(..)
            | Inner::FileList(..)
            | Inner::IpTorrents(..)
            | Inner::IpTorrentsGrab(..)
            | Inner::TorrentDay(..)
            | Inner::TorrentDayGrab(..)
            | Inner::BitHdtv(..)
            | Inner::BitHdtvGrab(..)
            | Inner::PixelHd(..)
            | Inner::PixelHdGrab(..)
            | Inner::SceneHd(..)
            | Inner::TorrentSyndikat(..)
            | Inner::AnimeBytes(..)
            | Inner::TorrentRss(..)
            | Inner::TorrentRssGrab(..)
            | Inner::Nebulance(..)
            | Inner::MTeamTp(..)
            | Inner::MTeamTpGrab(..)
            | Inner::LibbleGrab(..)
            | Inner::HdTorrentsGrab(..)
            | Inner::SpeedCdGrab(..)
            | Inner::XSpeedsGrab(..)
            | Inner::TorrentBytesGrab(..)
            | Inner::RevolutionTtGrab(..)
            | Inner::NorBitsGrab(..)
            | Inner::ImmortalSeedGrab(..)
            | Inner::PreToMeGrab(..)
            | Inner::UniotakuGrab(..)
            | Inner::Redacted(..)
            | Inner::RedactedGrab(..)
            | Inner::Simurg(..)
            | Inner::SimurgGrab(..) => false,
        }
    }
    fn logging_in(&self) -> bool {
        match &self.0 {
            Inner::Shazbat(r) => r.logging_in(),
            Inner::ShazbatGrab(..) => false,
            Inner::GazelleGames(_) | Inner::GazelleGamesGrab(_) => false,
            Inner::MyAnonamouse(_) | Inner::MyAnonamouseGrab(..) => false,
            Inner::Headphones(..) => false,
            Inner::NzbIndex(..) => false,
            Inner::TorrentsCsv(..) => false,
            Inner::Knaben(..) => false,
            Inner::TorrentPotato(..) => false,
            Inner::Toloka(r) => r.logging_in(),
            Inner::RuTracker(r) => r.logging_in(),
            Inner::Anidub(r) => r.logging_in(),
            Inner::LostFilm(r) => r.logging_in(),
            Inner::TolokaGrab(..) => false,
            Inner::RuTrackerGrab(..) => false,
            Inner::AnidubGrab(..) => false,
            Inner::Anilibria(..)
            | Inner::AudioBookBay(..)
            | Inner::AudioBookBayGrab(..)
            | Inner::MejorTorrent(..)
            | Inner::MejorTorrentGrab(..)
            | Inner::DonTorrent(..)
            | Inner::DonTorrentGrab(..)
            | Inner::TamilMv(..) => false,
            Inner::SubsPlease(..) => false,
            Inner::Anidex(..) => false,
            Inner::BakaBt(r) => r.logging_in(),
            Inner::BakaBtGrab(..) => false,
            Inner::AvistaZ(r) => r.logging_in(),
            Inner::AvistaZGrab(r) => r.logging_in(),
            Inner::GreatPosterWall(r) => r.logging_in(),
            Inner::GreatPosterWallGrab(r) => r.logging_in(),
            Inner::Libble(r) => r.logging_in(),
            Inner::HdTorrents(r) => r.logging_in(),
            Inner::SpeedCd(r) => r.logging_in(),
            Inner::XSpeeds(r) => r.logging_in(),
            Inner::TorrentBytes(r) => r.logging_in(),
            Inner::RevolutionTt(r) => r.logging_in(),
            Inner::SpeedApp(r) => r.logging_in(),
            Inner::SpeedAppGrab(r) => r.logging_in(),
            Inner::TorrentNetwork(r) => r.logging_in(),
            Inner::TorrentNetworkGrab(r) => r.logging_in(),
            Inner::NorBits(r) => r.logging_in(),
            Inner::ImmortalSeed(r) => r.logging_in(),
            Inner::PreToMe(r) => r.logging_in(),
            Inner::Uniotaku(r) => r.logging_in(),
            Inner::Ptp(..)
            | Inner::PtpGrab(..)
            | Inner::Btn(..)
            | Inner::HdBits(..)
            | Inner::BeyondHd(..)
            | Inner::FileList(..)
            | Inner::IpTorrents(..)
            | Inner::IpTorrentsGrab(..)
            | Inner::TorrentDay(..)
            | Inner::TorrentDayGrab(..)
            | Inner::BitHdtv(..)
            | Inner::BitHdtvGrab(..)
            | Inner::PixelHd(..)
            | Inner::PixelHdGrab(..)
            | Inner::SceneHd(..)
            | Inner::TorrentSyndikat(..)
            | Inner::AnimeBytes(..)
            | Inner::TorrentRss(..)
            | Inner::TorrentRssGrab(..)
            | Inner::Nebulance(..)
            | Inner::MTeamTp(..)
            | Inner::MTeamTpGrab(..)
            | Inner::LibbleGrab(..)
            | Inner::HdTorrentsGrab(..)
            | Inner::SpeedCdGrab(..)
            | Inner::XSpeedsGrab(..)
            | Inner::TorrentBytesGrab(..)
            | Inner::RevolutionTtGrab(..)
            | Inner::NorBitsGrab(..)
            | Inner::ImmortalSeedGrab(..)
            | Inner::PreToMeGrab(..)
            | Inner::UniotakuGrab(..)
            | Inner::Redacted(..)
            | Inner::RedactedGrab(..)
            | Inner::Simurg(..)
            | Inner::SimurgGrab(..) => false,
        }
    }
    fn adopt_session(&mut self, session: Session) {
        match &mut self.0 {
            Inner::Shazbat(r) => r.adopt_session(session),
            Inner::ShazbatGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::GazelleGames(_) | Inner::GazelleGamesGrab(_) => panic!("{}: no login to adopt", self.name()),
            Inner::MyAnonamouse(_) | Inner::MyAnonamouseGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::Headphones(..) => panic!("{}: no login to adopt", self.name()),
            Inner::NzbIndex(..) => panic!("{}: no login to adopt", self.name()),
            Inner::TorrentsCsv(..) => panic!("{}: no login to adopt", self.name()),
            Inner::Knaben(..) => panic!("{}: no login to adopt", self.name()),
            Inner::TorrentPotato(..) => panic!("{}: no login to adopt", self.name()),
            Inner::Toloka(r) => r.adopt_session(session),
            Inner::RuTracker(r) => r.adopt_session(session),
            Inner::Anidub(r) => r.adopt_session(session),
            Inner::LostFilm(r) => r.adopt_session(session),
            Inner::TolokaGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::RuTrackerGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::AnidubGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::Anilibria(..)
            | Inner::AudioBookBay(..)
            | Inner::AudioBookBayGrab(..)
            | Inner::MejorTorrent(..)
            | Inner::MejorTorrentGrab(..)
            | Inner::DonTorrent(..)
            | Inner::DonTorrentGrab(..)
            | Inner::TamilMv(..) => panic!("{}: no login to adopt", self.name()),
            Inner::SubsPlease(..) => panic!("{}: no login to adopt", self.name()),
            Inner::Anidex(..) => panic!("{}: no login to adopt", self.name()),
            Inner::BakaBt(r) => r.adopt_session(session),
            Inner::BakaBtGrab(..) => panic!("{}: no login to adopt", self.name()),
            Inner::AvistaZ(r) => r.adopt_session(session),
            Inner::AvistaZGrab(r) => r.adopt_session(session),
            Inner::GreatPosterWall(r) => r.adopt_session(session),
            Inner::GreatPosterWallGrab(r) => r.adopt_session(session),
            Inner::Libble(r) => r.adopt_session(session),
            Inner::HdTorrents(r) => r.adopt_session(session),
            Inner::SpeedCd(r) => r.adopt_session(session),
            Inner::XSpeeds(r) => r.adopt_session(session),
            Inner::TorrentBytes(r) => r.adopt_session(session),
            Inner::RevolutionTt(r) => r.adopt_session(session),
            Inner::SpeedApp(r) => r.adopt_session(session),
            Inner::SpeedAppGrab(r) => r.adopt_session(session),
            Inner::TorrentNetwork(r) => r.adopt_session(session),
            Inner::TorrentNetworkGrab(r) => r.adopt_session(session),
            Inner::NorBits(r) => r.adopt_session(session),
            Inner::ImmortalSeed(r) => r.adopt_session(session),
            Inner::PreToMe(r) => r.adopt_session(session),
            Inner::Uniotaku(r) => r.adopt_session(session),
            Inner::Ptp(..)
            | Inner::PtpGrab(..)
            | Inner::Btn(..)
            | Inner::HdBits(..)
            | Inner::BeyondHd(..)
            | Inner::FileList(..)
            | Inner::IpTorrents(..)
            | Inner::IpTorrentsGrab(..)
            | Inner::TorrentDay(..)
            | Inner::TorrentDayGrab(..)
            | Inner::BitHdtv(..)
            | Inner::BitHdtvGrab(..)
            | Inner::PixelHd(..)
            | Inner::PixelHdGrab(..)
            | Inner::SceneHd(..)
            | Inner::TorrentSyndikat(..)
            | Inner::AnimeBytes(..)
            | Inner::TorrentRss(..)
            | Inner::TorrentRssGrab(..)
            | Inner::Nebulance(..)
            | Inner::MTeamTp(..)
            | Inner::MTeamTpGrab(..)
            | Inner::LibbleGrab(..)
            | Inner::HdTorrentsGrab(..)
            | Inner::SpeedCdGrab(..)
            | Inner::XSpeedsGrab(..)
            | Inner::TorrentBytesGrab(..)
            | Inner::RevolutionTtGrab(..)
            | Inner::NorBitsGrab(..)
            | Inner::ImmortalSeedGrab(..)
            | Inner::PreToMeGrab(..)
            | Inner::UniotakuGrab(..)
            | Inner::Redacted(..)
            | Inner::RedactedGrab(..)
            | Inner::Simurg(..)
            | Inner::SimurgGrab(..) => panic!("{}: no login to adopt", self.name()),
        }
    }
    fn session(&self) -> &Session {
        match &self.0 {
            Inner::Shazbat(r) => r.session(),
            Inner::ShazbatGrab(r) => r.session(),
            Inner::GazelleGames(r) => r.session(),
            Inner::GazelleGamesGrab(r) => r.session(),
            Inner::MyAnonamouse(r) => r.session(),
            Inner::MyAnonamouseGrab(_, s) => s,
            Inner::Headphones(_, s) => s,
            Inner::NzbIndex(_, s) => s,
            Inner::TorrentsCsv(_, s) => s,
            Inner::Knaben(_, s) => s,
            Inner::TorrentPotato(_, s) => s,
            Inner::Toloka(r) => r.session(),
            Inner::RuTracker(r) => r.session(),
            Inner::Anidub(r) => r.session(),
            Inner::LostFilm(r) => r.session(),
            Inner::TolokaGrab(r) => r.session(),
            Inner::RuTrackerGrab(r) => r.session(),
            Inner::AnidubGrab(r) => r.session(),
            Inner::Anilibria(_, s)
            | Inner::AudioBookBay(_, s)
            | Inner::AudioBookBayGrab(_, s)
            | Inner::MejorTorrent(_, s)
            | Inner::MejorTorrentGrab(_, s)
            | Inner::DonTorrent(_, s)
            | Inner::DonTorrentGrab(_, s)
            | Inner::TamilMv(_, s) => s,
            Inner::SubsPlease(_, s) => s,
            Inner::Anidex(_, s) => s,
            Inner::BakaBt(r) => r.session(),
            Inner::BakaBtGrab(r) => r.session(),
            Inner::AvistaZ(r) => r.session(),
            Inner::AvistaZGrab(r) => r.session(),
            Inner::GreatPosterWall(r) => r.session(),
            Inner::GreatPosterWallGrab(r) => r.session(),
            Inner::Libble(r) => r.session(),
            Inner::LibbleGrab(r) => r.session(),
            Inner::HdTorrents(r) => r.session(),
            Inner::HdTorrentsGrab(r) => r.session(),
            Inner::SpeedCd(r) => r.session(),
            Inner::SpeedCdGrab(r) => r.session(),
            Inner::XSpeeds(r) => r.session(),
            Inner::XSpeedsGrab(r) => r.session(),
            Inner::TorrentBytes(r) => r.session(),
            Inner::RevolutionTt(r) => r.session(),
            Inner::SpeedApp(r) => r.session(),
            Inner::SpeedAppGrab(r) => r.session(),
            Inner::TorrentNetwork(r) => r.session(),
            Inner::TorrentNetworkGrab(r) => r.session(),
            Inner::NorBits(r) => r.session(),
            Inner::ImmortalSeed(r) => r.session(),
            Inner::PreToMe(r) => r.session(),
            Inner::TorrentBytesGrab(r) => r.session(),
            Inner::RevolutionTtGrab(r) => r.session(),
            Inner::NorBitsGrab(r) => r.session(),
            Inner::ImmortalSeedGrab(r) => r.session(),
            Inner::PreToMeGrab(r) => r.session(),
            Inner::Uniotaku(r) => r.session(),
            Inner::UniotakuGrab(r) => r.session(),
            Inner::Ptp(_, s)
            | Inner::PtpGrab(_, s)
            | Inner::Btn(_, s)
            | Inner::HdBits(_, s)
            | Inner::BeyondHd(_, s)
            | Inner::FileList(_, s)
            | Inner::IpTorrents(_, s)
            | Inner::IpTorrentsGrab(_, s)
            | Inner::TorrentDay(_, s)
            | Inner::TorrentDayGrab(_, s)
            | Inner::BitHdtv(_, s)
            | Inner::BitHdtvGrab(_, s)
            | Inner::PixelHd(_, s)
            | Inner::PixelHdGrab(_, s)
            | Inner::SceneHd(_, s)
            | Inner::TorrentSyndikat(_, s)
            | Inner::AnimeBytes(_, s)
            | Inner::TorrentRss(_, s)
            | Inner::TorrentRssGrab(_, s)
            | Inner::Nebulance(_, s)
            | Inner::MTeamTp(_, s)
            | Inner::MTeamTpGrab(_, s)
            | Inner::Redacted(_, s)
            | Inner::RedactedGrab(_, s)
            | Inner::Simurg(_, s)
            | Inner::SimurgGrab(_, s) => s,
        }
    }
    fn failed(&self) -> bool {
        each!(&self.0, r => r.failed())
    }
    /// Prowlarr backs a native tracker off by the `Retry-After` of a login answered 429 as of a
    /// search's (observed, AvistaZ `c-login-429`: `Retry-After: 600` gave 900 s).
    fn login_429_is_limit(&self) -> bool {
        true
    }
}

/// How an answer's torrents went for the native trackers, as a definition's rows go:
/// a torrent that cannot be read ([`SearchError::Row`]: a field missing, a date or link
/// that cannot be read) is left out and the others are kept, where Prowlarr fails the whole
/// search on it; an answer none of whose torrents could be read fails with the first one's
/// error as it is, so a site whose API changed under the tracker is still seen failing. Any
/// other error is the search's. Torrents dropped by a filter (freeleech only, categories, the
/// term's words) count as read.
#[derive(Default)]
pub(crate) struct Rows {
    read: usize,
    unread: usize,
    /// The first torrent left out: its place in the search's answers and why.
    first: Option<(usize, String)>,
}

impl Rows {
    /// The next torrent's reading (counted from 0 over the whole search): `Some` when read,
    /// `None` when left out.
    pub(crate) fn count<T>(&mut self, read: Result<T, SearchError>) -> Result<Option<T>, SearchError> {
        let i = self.read + self.unread;
        match read {
            Ok(x) => {
                self.read += 1;
                Ok(Some(x))
            }
            Err(SearchError::Row(why)) => {
                self.unread += 1;
                if self.first.is_none() {
                    self.first = Some((i, why));
                }
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// The search's outcome with these releases, or the first torrent's error when none was read.
    pub(crate) fn end(self, releases: Releases) -> Result<Outcome, SearchError> {
        Ok(Outcome { releases, grabbed: None, unread: self.finish()? })
    }

    /// The torrents left out, or the first one's error when none was read.
    pub(crate) fn finish(self) -> Result<Option<Unread>, SearchError> {
        Ok(match self.first {
            None => None,
            Some((_, why)) if self.read == 0 => return Err(SearchError::Row(why)),
            Some((i, why)) => Some(Unread { rows: self.unread, first: format!("row {i}: {why}") }),
        })
    }
}

/// Run a search to the end with a function that answers requests (tests).
pub fn run_blocking(
    mut run: impl Run,
    mut send: impl FnMut(&dredgr_engine::search::Request) -> Response,
) -> Result<dredgr_engine::search::Outcome, dredgr_engine::search::SearchError> {
    loop {
        match run.step() {
            Step::Request(req) => {
                let more = run.alongside();
                for req in std::iter::once(&req).chain(&more) {
                    let resp = send(req);
                    run.feed(resp);
                }
            }
            Step::Done(outcome) => return outcome,
        }
    }
}

/// A query string's pair: the key as written (`discount[]` keeps its brackets, as Prowlarr
/// sends it) and the value form-encoded (.NET's `WebUtility.UrlEncode`: a space as `+`).
pub(crate) fn push_pair(out: &mut String, key: &str, value: &str) {
    if !out.is_empty() && !out.ends_with('?') {
        out.push('&');
    }
    out.push_str(key);
    out.push('=');
    dredgr_engine::filter::push_url_encoded(value, out);
}

/// Whether a `Content-Type` names JSON as Prowlarr's check does (`application/json` anywhere in
/// it, so `; charset=utf-8` passes and `application/problem+json` does not), but in any case: a
/// media type's type and subtype are case-insensitive (RFC 9110, section 8.3.1).
pub(crate) fn names_json(content_type: &str) -> bool {
    names_type(content_type, "application/json")
}

/// Whether `content_type` holds the media type `media` (lower case) anywhere, in any case.
pub(crate) fn names_type(content_type: &str, media: &str) -> bool {
    content_type.as_bytes().windows(media.len()).any(|w| w.eq_ignore_ascii_case(media.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the replays do not reach: an unknown tracker or setting, an error other than a row's
    /// while rows are counted, and the trackers whose session is a cookie.
    #[test]
    fn cases_the_replays_miss() {
        assert!(Native::new("nope", "https://x.test/", &[]).is_err_and(|e| e.starts_with("no native tracker nope")));
        let setting = [("nope".to_string(), "1".to_string())];
        assert!(Native::new("nebulance", "https://x.test/", &setting).is_err_and(|e| e.ends_with(": no setting nope")));
        let mut rows = Rows::default();
        assert!(matches!(rows.count(Err::<u32, _>(SearchError::Response("no".into()))), Err(SearchError::Response(_))));
        assert!(
            ["alpharatio", "immortalseed", "pretome", "uniotaku", "brokenstones", "desigaane"]
                .into_iter()
                .all(session_is_cookies)
        );
        assert!(!session_is_cookies("hdbits"));
    }
}
