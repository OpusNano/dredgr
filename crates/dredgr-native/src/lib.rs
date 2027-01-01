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
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Outcome, Query, Request, Response, Run, SearchError, Step, Unread};

use avistaz::AvistaZ;
use greatposterwall::{GreatPosterWall, Kind};
use redacted::Redacted;
use speedapp::SpeedApp;
use torrentnetwork::TorrentNetwork;

pub(crate) use asker::TrackerRun;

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

macro_rules! caps_and_base {
    () => {
        fn caps(&self) -> &dredgr_engine::newznab::Caps {
            &self.caps
        }
        fn base_url(&self) -> &str {
            &self.base
        }
    };
}

macro_rules! form_login_tracker {
    ($t:ty, $site:expr) => {
        impl crate::Tracker for $t {
            caps_and_base!();
            fn search<'a>(
                &'a self,
                session: &'a mut dredgr_engine::login::Session,
                query: &'a dredgr_engine::search::Query,
                clock: dredgr_engine::date::Clock<'a>,
            ) -> crate::TrackerRun<'a> {
                crate::formlogin::search(self, &$site, session, query, clock)
            }
            fn grab<'a>(
                &'a self,
                session: &'a mut dredgr_engine::login::Session,
                link: &str,
            ) -> Option<crate::TrackerRun<'a>> {
                Some(crate::formlogin::grab(&self.base, link).run(session))
            }
        }
    };
}

pub mod alpharatio;
pub mod anidex;
pub mod anidub;
pub mod anilibria;
pub mod animebytes;
mod asker;
pub mod audiobookbay;
pub mod avistaz;
pub mod bakabt;
pub mod beyondhd;
pub mod bithdtv;
pub mod brokenstones;
pub mod btn;
mod cookie;
mod crawler;
pub mod desigaane;
pub mod dicmusic;
pub mod dontorrent;
pub mod filelist;
mod formlogin;
mod forumlogin;
mod gazelle;
pub mod gazellegames;
pub mod greatposterwall;
pub mod hdbits;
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
mod sha256;
mod shape;
mod shared;
pub mod shazbat;
pub mod simurg;
mod single;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Text,
    /// Text that is a secret: never shown back or logged.
    Password,
    Checkbox,
    /// Any of these options, `(value, label)`, written as values joined by commas (HDBits'
    /// codecs); none chosen is no filter.
    MultiSelect(&'static [(&'static str, &'static str)]),
    /// One of these options, `(value, label)`, its value as text (IPTorrents' sort order).
    Select(&'static [(&'static str, &'static str)]),
    Number,
}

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
    /// Kept out of logs and error answers though shown back (a user name); a password's value
    /// always is.
    pub redacted: bool,
}

impl Setting {
    const fn new(kind: SettingKind, name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { name, label, kind, help, required: false, default: "", redacted: false }
    }

    pub const fn text(name: &'static str, label: &'static str, help: &'static str, required: bool) -> Self {
        Self { required, ..Self::new(SettingKind::Text, name, label, help) }
    }

    pub const fn password(name: &'static str, label: &'static str, help: &'static str, required: bool) -> Self {
        Self { required, ..Self::new(SettingKind::Password, name, label, help) }
    }

    pub const fn checkbox(name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { default: "false", ..Self::new(SettingKind::Checkbox, name, label, help) }
    }

    pub const fn checkbox_on(name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { default: "true", ..Self::new(SettingKind::Checkbox, name, label, help) }
    }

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

    pub const fn redacted(self) -> Self {
        Self { redacted: true, ..self }
    }

    pub const USERNAME: Self = Self::text("username", "Username", "Site Username", true).redacted();
    pub const PASSWORD: Self = Self::password("password", "Password", "Site Password", true);
    pub const FREELEECH_TOKEN: Self = Self::select(
        "useFreeleechToken",
        "Use Freeleech Tokens",
        "When to use freeleech tokens",
        greatposterwall::TOKENS,
        "0",
    );
    pub const FREELEECH_ONLY: Self =
        Self::checkbox("freeleechOnly", "Freeleech Only", "Search freeleech releases only");

    /// Whether the value is a secret, written and never shown again: a password's. A user name
    /// is shown, as Prowlarr shows it, but kept out of logs and error answers with the secrets
    /// ([`Native::secrets`]).
    pub fn secret(&self) -> bool {
        self.kind == SettingKind::Password
    }

    fn hidden(&self) -> bool {
        self.redacted || self.secret()
    }
}

#[derive(Debug)]
pub struct Spec {
    pub id: &'static str,
    /// Its name as Prowlarr shows it (`AvistaZ`, `BroadcasTheNet`).
    pub name: &'static str,
    /// Prowlarr's implementation of it, as its schema and a backup name it (`AvistaZ`,
    /// `BroadcastheNet`): what the importer matches.
    pub implementation: &'static str,
    pub description: &'static str,
    pub language: &'static str,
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

/// The standard and custom categories of the site category `id` (in any case) in `table`, one
/// pair per row naming it, in the table's order (Prowlarr's: XSpeeds' TOTM is
/// `5000,100139,2000,100139`, observed `cat-totm`).
pub(crate) fn site_categories(table: &[(&str, u32, &str)], id: &str) -> Vec<u32> {
    let pair = |&(tracker, standard, _): &(&str, u32, &str)| [standard, dredgr_engine::categories::custom_id(tracker)];
    table.iter().filter(|(tracker, ..)| tracker.eq_ignore_ascii_case(id)).flat_map(pair).collect()
}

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

/// A tracker dredgr once ran with its own code and now runs through a definition.
#[derive(Debug)]
pub struct Retired {
    /// The native id an indexer was saved with.
    pub id: &'static str,
    /// Prowlarr's implementation name for its own code of the tracker (a backup's indexer).
    pub implementation: &'static str,
    /// The definition that runs the tracker now.
    pub definition: &'static str,
    pub saved: Saved,
}

/// What becomes of an indexer saved with a retired tracker's native id.
#[derive(Debug)]
pub enum Saved {
    /// It moves to the definition, which asks for these settings too, by name: they are kept.
    Moves(&'static [&'static str]),
    /// It stays as saved and fails, naming the definition and this, which the definition asks for
    /// and no saved setting holds.
    Lacks(&'static str),
}

impl Retired {
    /// Why an indexer with the native id cannot run, and what runs the site now.
    fn refusal(&self) -> String {
        let now =
            format!("the native tracker {} is retired: the definition {} runs the site now", self.id, self.definition);
        match self.saved {
            Saved::Moves(_) => now,
            Saved::Lacks(what) => format!("{now} and asks for {what}; add an indexer of that definition instead"),
        }
    }
}

/// HD-Torrents: its login form asks for a `csrfToken` since 2026-11, which the definition reads
/// and the tracker's own code never sent; Prowlarr marked its code obsolete for the definition
/// (Prowlarr commit 9a0262c9c1, Prowlarr/Indexers commit 9246a15ec7).
///
/// Secret Cinema: Prowlarr marked its code obsolete (Prowlarr commit 1c530df355) for the definition,
/// which reads the site's Torznab API.
pub const RETIRED: &[Retired] = &[
    Retired {
        id: "hdtorrents",
        implementation: "HDTorrents",
        definition: "hdtorrents",
        saved: Saved::Moves(&["username", "password"]),
    },
    Retired {
        id: "secretcinema",
        implementation: "SecretCinema",
        definition: "secretcinema",
        saved: Saved::Lacks("the site's API key"),
    },
];

/// The retired tracker saved as native `id`, if it is one.
pub fn retired(id: &str) -> Option<&'static Retired> {
    RETIRED.iter().find(|r| r.id == id)
}

/// The trackers Prowlarr has no indexer for, verified against Jackett instead (their
/// `compared_with` is the Jackett version).
pub const JACKETT_ONLY: &[&str] =
    &["simurg", "torrentnetwork", "anilibria", "audiobookbay", "mejortorrent", "dontorrent", "lostfilm", "tamilmv"];

/// Every native tracker's spec, in a fixed order: the order of the schema answers and the one
/// the import matches implementations in.
pub fn trackers() -> impl Iterator<Item = &'static Spec> + Clone {
    BUILT.iter().map(|&(spec, ..)| spec)
}

/// Whether the tracker of that id is a Usenet indexer: its releases nzb files, written as
/// Newznab's and synced to the apps as a Newznab indexer (NZBIndex); every other is a
/// torrent tracker.
pub fn usenet(id: &str) -> bool {
    matches!(id, "headphones" | "nzbindex")
}

pub fn spec(id: &str) -> Option<&'static Spec> {
    trackers().find(|s| s.id == id)
}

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
/// `status_cookies`; DICMusic's, BrokenStones', DesiGaane's, Libble's, HD-Torrents', Speed.CD's, XSpeeds', TorrentBytes', RevolutionTT's, NorBits', AlphaRatio's, ImmortalSeed's, PreToMe's and UniOtaku's the same): an import takes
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
        || id == dicmusic::SPEC.id
        || id == brokenstones::SPEC.id
        || id == desigaane::SPEC.id
        || id == libble::SPEC.id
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

pub struct Native {
    spec: &'static Spec,
    spacing: Duration,
    tracker: Box<dyn Tracker>,
}

impl std::fmt::Debug for Native {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Native").field("id", &self.spec.id).field("base_url", &self.base_url()).finish_non_exhaustive()
    }
}

/// A configured native tracker's behaviour; the defaults are a tracker's whose files are fetched
/// as linked, whose test sends the search an app's RSS check sends with the session as it is,
/// whose login shows no captcha and who derives no secret from its settings.
pub(crate) trait Tracker: Send + Sync {
    fn caps(&self) -> &Caps;
    fn base_url(&self) -> &str;
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a>;
    /// A grab of `link` for a tracker whose files need a request of its own ([`Native::grab`]).
    fn grab<'a>(&'a self, _session: &'a mut Session, _link: &str) -> Option<TrackerRun<'a>> {
        None
    }
    /// What the tracker derives from its settings and must never write ([`Native::secrets`]).
    fn derived_secrets(&self) -> Vec<&str> {
        Vec::new()
    }
    fn test_term(&self) -> Option<&'static str> {
        None
    }
    fn before_test(&self, _session: &mut Session) {}
    fn takes_captcha(&self) -> bool {
        false
    }
    fn captcha<'a>(&'a self, _session: &'a mut Session, _clock: Clock<'a>) -> Option<TrackerRun<'a>> {
        None
    }
}

/// Least time between two requests of a tracker that sets no limit of its own: Prowlarr's
/// default.
const DEFAULT_SPACING: Duration = Duration::from_secs(2);

/// How [`BUILT`] makes a tracker: from the base URL (absolute, with a trailing slash) and the
/// settings by name (`""` for one not set); an error says which setting is wrong.
type Build = for<'s> fn(String, &dyn Fn(&str) -> &'s str) -> Result<Box<dyn Tracker>, String>;

/// Every native tracker, in the order of [`trackers`]: its spec, the least time between two
/// requests (the tracker's own limit, as Prowlarr's implementation keeps it) and how it is made
/// from a base URL; none for TorrentPotato and the Torrent RSS Feeds, built at their feed's URL.
static BUILT: &[(&Spec, Duration, Option<Build>)] = &[
    (&gazellegames::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(gazellegames::GazelleGames::new(b, g)?)))),
    (&myanonamouse::SPEC, myanonamouse::SPACING, Some(|b, g| Ok(Box::new(myanonamouse::MyAnonamouse::new(b, g))))),
    (&headphones::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(headphones::Headphones::new(b, g))))),
    (&nzbindex::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(nzbindex::NzbIndex::new(b, g))))),
    (&shazbat::SPEC, shazbat::SPACING, Some(|b, g| Ok(Box::new(shazbat::Shazbat::new(b, g)?)))),
    (&torrentscsv::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(torrentscsv::TorrentsCsv::new(b, g))))),
    (&torrentpotato::SPEC, DEFAULT_SPACING, None),
    (&knaben::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(knaben::Knaben::new(b, g))))),
    (&toloka::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(toloka::Toloka::new(b, g))))),
    (&rutracker::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(rutracker::RuTracker::new(b, g))))),
    (&anidub::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(anidub::Anidub::new(b, g))))),
    (&lostfilm::SPEC, lostfilm::SPACING, Some(|b, g| Ok(Box::new(lostfilm::LostFilm::new(b, g)?)))),
    (&subsplease::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(subsplease::SubsPlease::new(b, g))))),
    (&anidex::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(anidex::Anidex::new(b, g))))),
    (&bakabt::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(bakabt::BakaBt::new(b, g))))),
    (&avistaz::AVISTAZ.spec, avistaz::SPACING, Some(|b, g| Ok(Box::new(AvistaZ::new(&avistaz::AVISTAZ, b, g))))),
    (&avistaz::CINEMAZ.spec, avistaz::SPACING, Some(|b, g| Ok(Box::new(AvistaZ::new(&avistaz::CINEMAZ, b, g))))),
    (&avistaz::PRIVATEHD.spec, avistaz::SPACING, Some(|b, g| Ok(Box::new(AvistaZ::new(&avistaz::PRIVATEHD, b, g))))),
    (&avistaz::EXOTICAZ.spec, avistaz::SPACING, Some(|b, g| Ok(Box::new(AvistaZ::new(&avistaz::EXOTICAZ, b, g))))),
    (&avistaz::ANIMEZ.spec, avistaz::SPACING, Some(|b, g| Ok(Box::new(AvistaZ::new(&avistaz::ANIMEZ, b, g))))),
    (&ptp::SPEC, ptp::SPACING, Some(|b, g| Ok(Box::new(ptp::Ptp::new(b, g))))),
    (&btn::SPEC, btn::SPACING, Some(|b, g| Ok(Box::new(btn::Btn::new(b, g))))),
    (&hdbits::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(hdbits::HdBits::new(b, g))))),
    (&beyondhd::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(beyondhd::BeyondHd::new(b, g))))),
    (&filelist::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(filelist::FileList::new(b, g))))),
    (&iptorrents::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(iptorrents::IpTorrents::new(b, g))))),
    (&torrentday::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(torrentday::TorrentDay::new(b, g))))),
    (&animebytes::SPEC, animebytes::SPACING, Some(|b, g| Ok(Box::new(animebytes::AnimeBytes::new(b, g))))),
    (&torrentrss::SPEC, DEFAULT_SPACING, None),
    (&torrentrss::SHOWRSS, DEFAULT_SPACING, None),
    (&nebulance::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(nebulance::Nebulance::new(b, g))))),
    (&mteamtp::SPEC, mteamtp::SPACING, Some(|b, g| Ok(Box::new(mteamtp::MTeamTp::new(b, g)?)))),
    (
        &greatposterwall::SPEC,
        DEFAULT_SPACING,
        Some(|b, g| Ok(Box::new(GreatPosterWall::new(Kind::GreatPosterWall, b, g)?))),
    ),
    (&redacted::REDACTED.spec, redacted::SPACING, Some(|b, g| Ok(Box::new(Redacted::new(&redacted::REDACTED, b, g)?)))),
    (
        &redacted::ORPHEUS.spec,
        redacted::ORPHEUS_SPACING,
        Some(|b, g| Ok(Box::new(Redacted::new(&redacted::ORPHEUS, b, g)?))),
    ),
    (&simurg::SPEC, simurg::SPACING, Some(|b, g| Ok(Box::new(simurg::Simurg::new(b, g)?)))),
    (&dicmusic::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(GreatPosterWall::new(Kind::DicMusic, b, g)?)))),
    (&brokenstones::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(GreatPosterWall::new(Kind::BrokenStones, b, g)?)))),
    (&desigaane::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(GreatPosterWall::new(Kind::DesiGaane, b, g)?)))),
    (&libble::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(libble::Libble::new(b, g))))),
    (&speedcd::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(speedcd::SpeedCd::new(b, g))))),
    (&xspeeds::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(xspeeds::XSpeeds::new(b, g))))),
    (&torrentbytes::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(torrentbytes::TorrentBytes::new(b, g))))),
    (&revolutiontt::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(revolutiontt::RevolutionTt::new(b, g))))),
    (&bithdtv::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(bithdtv::BitHdtv::new(b, g))))),
    (&pixelhd::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(pixelhd::PixelHd::new(b, g))))),
    (&scenehd::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(scenehd::SceneHd::new(b, g))))),
    (
        &speedapp::SPEEDAPP.spec,
        speedapp::SPEEDAPP.spacing,
        Some(|b, g| Ok(Box::new(SpeedApp::new(&speedapp::SPEEDAPP, b, g)))),
    ),
    (
        &speedapp::RETROFLIX.spec,
        speedapp::RETROFLIX.spacing,
        Some(|b, g| Ok(Box::new(SpeedApp::new(&speedapp::RETROFLIX, b, g)))),
    ),
    (&torrentnetwork::SPEC, torrentnetwork::SPACING, Some(|b, g| Ok(Box::new(TorrentNetwork::new(b, g))))),
    (&anilibria::SPEC, anilibria::SPACING, Some(|b, g| Ok(Box::new(anilibria::Anilibria::new(b, g))))),
    (&audiobookbay::SPEC, audiobookbay::SPACING, Some(|b, _| Ok(Box::new(audiobookbay::AudioBookBay::new(b))))),
    (&mejortorrent::SPEC, mejortorrent::SPACING, Some(|b, g| Ok(Box::new(mejortorrent::MejorTorrent::new(b, g))))),
    (&dontorrent::SPEC, dontorrent::SPACING, Some(|b, g| Ok(Box::new(dontorrent::DonTorrent::new(b, g))))),
    (&tamilmv::SPEC, tamilmv::SPACING, Some(|b, g| Ok(Box::new(tamilmv::TamilMv::new(b, g))))),
    (&norbits::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(norbits::NorBits::new(b, g))))),
    (&alpharatio::SPEC, alpharatio::SPACING, Some(|b, g| Ok(Box::new(GreatPosterWall::new(Kind::AlphaRatio, b, g)?)))),
    (&immortalseed::SPEC, immortalseed::SPACING, Some(|b, g| Ok(Box::new(immortalseed::ImmortalSeed::new(b, g))))),
    (&pretome::SPEC, pretome::SPACING, Some(|b, g| Ok(Box::new(pretome::PreToMe::new(b, g))))),
    (&uniotaku::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(uniotaku::Uniotaku::new(b, g))))),
    (&torrentsyndikat::SPEC, DEFAULT_SPACING, Some(|b, g| Ok(Box::new(torrentsyndikat::TorrentSyndikat::new(b, g))))),
];

impl Native {
    /// The tracker `id` at `base_url` with `settings` (by name, as text; checkboxes `true` or
    /// `false`). Refused: an unknown tracker, a base URL that is not absolute, a setting the
    /// tracker does not have, a required one missing or empty.
    pub fn new(id: &str, base_url: &str, settings: &[(String, String)]) -> Result<Native, String> {
        let spec = spec(id).ok_or_else(|| match retired(id) {
            Some(r) => r.refusal(),
            None => {
                format!("no native tracker {id} (known: {})", trackers().map(|s| s.id).collect::<Vec<_>>().join(", "))
            }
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
            let mut tracker = torrentrss::TorrentRss::new(feed.to_string(), get)?;
            tracker.spec = spec;
            return Ok(Native { spec, spacing: DEFAULT_SPACING, tracker: Box::new(tracker) });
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
            let tracker = torrentpotato::TorrentPotato::new(api.to_string(), get)?;
            return Ok(Native { spec, spacing: DEFAULT_SPACING, tracker: Box::new(tracker) });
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
        match BUILT.iter().find(|(s, ..)| s.id == spec.id) {
            Some(&(spec, spacing, Some(build))) => build(base, &get).map(|tracker| Native { spec, spacing, tracker }),
            _ => unreachable!("every tracker but those built at their feed's URL is built here"),
        }
    }

    pub fn spec(&self) -> &'static Spec {
        self.spec
    }

    pub fn caps(&self) -> &Caps {
        self.tracker.caps()
    }

    /// The term the test action searches for where Prowlarr's test sends one: a tracker without
    /// RSS, whose empty search asks nothing (Prowlarr's `TestConnection` then searches `test`);
    /// none: the search an app's RSS check sends.
    pub fn test_term(&self) -> Option<&'static str> {
        self.tracker.test_term()
    }

    /// The session as the test action starts it, so that the settings are what is tested
    /// (MyAnonamouse forgets the `mam_id` the site set, observed `cookie-rotated`:
    /// Prowlarr's test sends the setting's); other trackers' unchanged.
    pub fn before_test(&self, session: &mut Session) {
        self.tracker.before_test(session);
    }

    /// The least time between two requests to the site: the tracker's own limit, as Prowlarr's
    /// implementation keeps it.
    pub fn spacing(&self) -> Duration {
        self.spacing
    }

    pub fn base_url(&self) -> &str {
        self.tracker.base_url()
    }

    /// The values never written to a log or an error answer: those of `settings` (the ones the
    /// indexer was made with) that the tracker's declaration marks as secret, as given and
    /// trimmed, and what the tracker derives from them. None is blank.
    pub fn secrets<'a>(&'a self, settings: &'a [(String, String)]) -> Vec<&'a str> {
        let declared = self
            .spec()
            .settings
            .iter()
            .filter(|d| d.hidden())
            .filter_map(|d| settings.iter().find(|(k, _)| k == d.name).map(|(_, v)| v.as_str()));
        let mut all = Vec::new();
        for v in declared.chain(self.tracker.derived_secrets()) {
            for v in [v, v.trim()] {
                if !v.is_empty() && !all.contains(&v) {
                    all.push(v);
                }
            }
        }
        all
    }

    pub fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> NativeRun<'a> {
        NativeRun(self.tracker.search(session, query, clock))
    }

    /// Whether the tracker's login can meet a captcha it shows for the user to answer
    /// ([`Native::captcha`]).
    pub fn takes_captcha(&self) -> bool {
        self.tracker.takes_captcha()
    }

    /// Fetch the login page and the captcha it shows now, kept in `session` for the next login
    /// to send with its answer; none for a tracker whose login shows none
    /// ([`Native::takes_captcha`]).
    pub fn captcha<'a>(&'a self, session: &'a mut Session, clock: Clock<'a>) -> Option<NativeRun<'a>> {
        self.tracker.captcha(session, clock).map(NativeRun)
    }

    /// Start a grab of `link` on `session`, for a tracker whose files need its session (AnimeZ's
    /// token); none for one whose files are fetched as linked (the caller does that).
    pub fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<NativeRun<'a>> {
        self.tracker.grab(session, link).map(NativeRun)
    }
}

/// A native tracker's search or grab in progress; driven as a definition's ([`Run`]).
pub struct NativeRun<'a>(pub(crate) TrackerRun<'a>);

impl NativeRun<'_> {
    /// Why Prowlarr would refuse to add the indexer, from the answer the search just read (a
    /// Torrent RSS Feed's checks of its feed): for the test before an add; none for every
    /// other tracker.
    pub fn refusal(&self) -> Option<&str> {
        self.0.refusal()
    }
}

fn one_of(lens: &[usize]) -> String {
    match lens {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")),
    }
}

pub fn multi_values(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|x| !x.is_empty())
}

impl Run for NativeRun<'_> {
    fn step(&mut self) -> Step {
        self.0.step()
    }
    fn feed(&mut self, response: Response) {
        self.0.feed(response)
    }
    fn alongside(&mut self) -> Vec<Request> {
        self.0.alongside()
    }
    fn alongside_spacing(&self) -> Duration {
        self.0.alongside_spacing()
    }
    fn login_due(&self) -> bool {
        self.0.login_due()
    }
    fn logging_in(&self) -> bool {
        self.0.logging_in()
    }
    fn adopt_session(&mut self, session: Session) {
        self.0.adopt_session(session)
    }
    fn session(&self) -> &Session {
        self.0.session()
    }
    fn failed(&self) -> bool {
        self.0.failed()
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

    /// The outcome of a search whose torrents are `rows`, each read by `torrent` into its release
    /// and peers (none: a filter dropped it), in order.
    pub(crate) fn collect<T>(
        rows: impl ExactSizeIterator<Item = T>,
        torrent: impl FnMut(T) -> Result<Option<(Release, Option<u64>)>, SearchError>,
    ) -> Result<Outcome, SearchError> {
        Rows::read_list(rows, Listing::default(), torrent)
    }

    /// The outcome of a search whose torrents are `rows`, each read by `torrent` (none: a filter
    /// dropped it), kept and ordered as `listing` says.
    pub(crate) fn read_list<T, R: ReadRow>(
        rows: impl ExactSizeIterator<Item = T>,
        listing: Listing<'_>,
        mut torrent: impl FnMut(T) -> Result<Option<R>, SearchError>,
    ) -> Result<Outcome, SearchError> {
        let mut tally = Rows::default();
        let mut read = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(Some(r)) = tally.count(torrent(row))? {
                read.push(r);
            }
        }
        tally.end_list(read, listing)
    }

    /// The search's outcome with the torrents read, `read` in the site's order, kept and ordered
    /// as `listing` says, or the first torrent's error when none was read.
    pub(crate) fn end_list<R: ReadRow>(self, read: Vec<R>, listing: Listing<'_>) -> Result<Outcome, SearchError> {
        let mut read: Vec<_> = read.into_iter().map(ReadRow::split).filter(|(r, _)| listing.keeps(r)).collect();
        if listing.newest_first {
            // A stable sort, as .NET's `OrderByDescending`: equal dates keep the site's order.
            read.sort_by_key(|(r, _)| std::cmp::Reverse(r.published));
        }
        let mut releases = Releases::default();
        releases.reserve(read.len(), 256);
        for (release, peers) in &read {
            releases.push_with_peers(release, *peers);
        }
        if listing.unique {
            releases.dedup_by_guid();
        }
        self.end(releases)
    }

    /// As [`collect`](Self::collect), a torrent listed twice one release (the first kept).
    pub(crate) fn collect_unique<T>(
        rows: impl ExactSizeIterator<Item = T>,
        mut torrent: impl FnMut(T) -> Result<Option<(Release, Option<u64>)>, SearchError>,
    ) -> Result<Outcome, SearchError> {
        let mut seen = std::collections::HashSet::new();
        Rows::collect(rows, |row| Ok(torrent(row)?.filter(|(release, _)| seen.insert(release.guid.clone()))))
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

/// Which of a list's read torrents a search keeps, and in what order.
#[derive(Clone, Copy, Default)]
pub(crate) struct Listing<'a> {
    /// Only releases in one of these categories ([`dredgr_engine::categories::wanted`]); none:
    /// every release, also one without a category.
    pub(crate) requested: Option<&'a [u32]>,
    /// Newest first by published date; otherwise the site's order.
    pub(crate) newest_first: bool,
    /// Only the first release of each guid ([`Releases::dedup_by_guid`]), after the ordering.
    pub(crate) unique: bool,
}

impl Listing<'_> {
    fn keeps(&self, release: &Release) -> bool {
        self.requested.is_none_or(|r| dredgr_engine::categories::wanted(&release.categories, r))
    }
}

pub(crate) trait ReadRow {
    /// The release and the Torznab peers to write with it (none: no peers value).
    fn split(self) -> (Release, Option<u64>);
}

impl ReadRow for Release {
    fn split(self) -> (Release, Option<u64>) {
        let peers = self.peers();
        (self, peers)
    }
}

impl ReadRow for (Release, u64) {
    fn split(self) -> (Release, Option<u64>) {
        (self.0, Some(self.1))
    }
}

impl ReadRow for (Release, Option<u64>) {
    fn split(self) -> (Release, Option<u64>) {
        self
    }
}

pub(crate) fn grabbed(g: dredgr_engine::search::Grabbed) -> Outcome {
    Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }
}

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

    /// A retired id or implementation still taken by a live tracker would leave an indexer
    /// both moved to the definition and run natively.
    #[test]
    fn retired_trackers_are_gone() {
        for r in RETIRED {
            assert!(trackers().all(|t| t.id != r.id && t.implementation != r.implementation), "{r:?}");
        }
        let refused = |id| Native::new(id, "https://x.test/", &[]).err().unwrap_or_default();
        assert_eq!(
            refused("hdtorrents"),
            "the native tracker hdtorrents is retired: the definition hdtorrents runs the site now"
        );
        assert_eq!(
            refused("secretcinema"),
            "the native tracker secretcinema is retired: the definition secretcinema runs the site now and asks for the site's API key; add an indexer of that definition instead"
        );
    }

    #[test]
    fn secrets_follow_the_declared_settings() {
        let settings: Vec<(String, String)> =
            [("username", "alice"), ("password", " hunter2 "), ("userAgent", "agent")]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .into();
        let native = Native::new("bakabt", "https://x.test/", &settings[..2]).unwrap();
        assert_eq!(native.secrets(&settings[..2]), ["alice", " hunter2 ", "hunter2"]);
        let cookie = [("cookie".to_string(), "c=1".to_string()), ("userAgent".to_string(), "agent".to_string())];
        let native = Native::new("pixelhd", "https://x.test/", &cookie).unwrap();
        assert_eq!(native.secrets(&cookie), ["c=1"]);
        assert!(native.secrets(&[]).is_empty());
    }
}
