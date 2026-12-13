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
use dredgr_engine::search::{Outcome, Query, Request, Response, Run, SearchError, Step, Unread};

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

/// [`Tracker::caps`] and [`Tracker::base_url`] of a tracker that keeps them in its `caps` and
/// `base` fields.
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
    /// Kept out of logs and error answers though shown back (a user name); a password's value
    /// always is.
    pub redacted: bool,
}

impl Setting {
    const fn new(kind: SettingKind, name: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { name, label, kind, help, required: false, default: "", redacted: false }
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

    /// This setting, kept out of logs and error answers though shown back.
    pub const fn redacted(self) -> Self {
        Self { redacted: true, ..self }
    }

    /// The user name most trackers log in with, required.
    pub const USERNAME: Self = Self::text("username", "Username", "Site Username", true).redacted();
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

    fn hidden(&self) -> bool {
        self.redacted || self.secret()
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
pub struct Native {
    spec: &'static Spec,
    spacing: Duration,
    tracker: Built,
}

/// An enum with one variant per type, and a macro `$each!(value, x => call)` making `call` on
/// whichever variant `value` holds. With a lifetime, each type also converts into the enum.
macro_rules! one_of {
    ($d:tt $each:ident $(#[$m:meta])* enum $name:ident { $($v:ident($t:ty),)* }) => {
        $(#[$m])* pub(crate) enum $name { $($v($t),)* }
        one_of!(@each $d $each $name $($v)*);
    };
    ($d:tt $each:ident $(#[$m:meta])* enum $name:ident<$lt:lifetime> { $($v:ident($t:ty),)* }) => {
        $(#[$m])* pub(crate) enum $name<$lt> { $($v($t),)* }
        $(impl<$lt> From<$t> for $name<$lt> {
            fn from(x: $t) -> Self {
                $name::$v(x)
            }
        })*
        one_of!(@each $d $each $name $($v)*);
    };
    (@each $d:tt $each:ident $name:ident $($v:ident)*) => {
        macro_rules! $each {
            ($d x:expr, $d r:ident => $d call:expr) => {
                match $d x { $($name::$v($d r) => $d call,)* }
            };
        }
    };
}

one_of! { $ each_tracker
    /// The trackers dispatched through [`Tracker`].
    #[derive(Debug)]
    enum Built {
        GazelleGames(gazellegames::GazelleGames),
        MyAnonamouse(myanonamouse::MyAnonamouse),
        Headphones(headphones::Headphones),
        NzbIndex(nzbindex::NzbIndex),
        Shazbat(shazbat::Shazbat),
        TorrentsCsv(torrentscsv::TorrentsCsv),
        Knaben(knaben::Knaben),
        Toloka(toloka::Toloka),
        RuTracker(rutracker::RuTracker),
        Anidub(anidub::Anidub),
        LostFilm(lostfilm::LostFilm),
        Anilibria(anilibria::Anilibria),
        AudioBookBay(audiobookbay::AudioBookBay),
        MejorTorrent(mejortorrent::MejorTorrent),
        DonTorrent(dontorrent::DonTorrent),
        TamilMv(tamilmv::TamilMv),
        SubsPlease(subsplease::SubsPlease),
        Anidex(anidex::Anidex),
        BakaBt(bakabt::BakaBt),
        AvistaZ(avistaz::AvistaZ),
        Ptp(ptp::Ptp),
        Btn(btn::Btn),
        HdBits(hdbits::HdBits),
        BeyondHd(beyondhd::BeyondHd),
        TorrentPotato(torrentpotato::TorrentPotato),
        FileList(filelist::FileList),
        IpTorrents(iptorrents::IpTorrents),
        TorrentDay(torrentday::TorrentDay),
        AnimeBytes(animebytes::AnimeBytes),
        TorrentRss(torrentrss::TorrentRss),
        Nebulance(nebulance::Nebulance),
        MTeamTp(mteamtp::MTeamTp),
        GreatPosterWall(greatposterwall::GreatPosterWall),
        Redacted(redacted::Redacted),
        Simurg(simurg::Simurg),
        Libble(libble::Libble),
        HdTorrents(hdtorrents::HdTorrents),
        SpeedCd(speedcd::SpeedCd),
        XSpeeds(xspeeds::XSpeeds),
        TorrentBytes(torrentbytes::TorrentBytes),
        RevolutionTt(revolutiontt::RevolutionTt),
        BitHdtv(bithdtv::BitHdtv),
        PixelHd(pixelhd::PixelHd),
        SceneHd(scenehd::SceneHd),
        TorrentSyndikat(torrentsyndikat::TorrentSyndikat),
        SpeedApp(speedapp::SpeedApp),
        TorrentNetwork(torrentnetwork::TorrentNetwork),
        NorBits(norbits::NorBits),
        ImmortalSeed(immortalseed::ImmortalSeed),
        PreToMe(pretome::PreToMe),
        Uniotaku(uniotaku::Uniotaku),
    }
}

/// A configured native tracker's behaviour; the defaults are a tracker's whose files are fetched
/// as linked, whose test sends the search an app's RSS check sends with the session as it is,
/// whose login shows no captcha and who derives no secret from its settings.
pub(crate) trait Tracker: std::fmt::Debug + Send + Sync {
    /// The caps the tracker answers with (Prowlarr's for it).
    fn caps(&self) -> &Caps;
    /// The base URL, with a trailing slash.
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

impl Tracker for Built {
    fn caps(&self) -> &Caps {
        each_tracker!(self, t => t.caps())
    }
    fn base_url(&self) -> &str {
        each_tracker!(self, t => t.base_url())
    }
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        each_tracker!(self, t => t.search(session, query, clock))
    }
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        each_tracker!(self, t => t.grab(session, link))
    }
    fn derived_secrets(&self) -> Vec<&str> {
        each_tracker!(self, t => t.derived_secrets())
    }
    fn test_term(&self) -> Option<&'static str> {
        each_tracker!(self, t => t.test_term())
    }
    fn before_test(&self, session: &mut Session) {
        each_tracker!(self, t => t.before_test(session))
    }
    fn takes_captcha(&self) -> bool {
        each_tracker!(self, t => t.takes_captcha())
    }
    fn captcha<'a>(&'a self, session: &'a mut Session, clock: Clock<'a>) -> Option<TrackerRun<'a>> {
        each_tracker!(self, t => t.captcha(session, clock))
    }
}

/// How [`BUILT`] makes a tracker: from the base URL (absolute, with a trailing slash) and the
/// settings by name (`""` for one not set); an error says which setting is wrong.
type Build = for<'s> fn(String, &dyn Fn(&str) -> &'s str) -> Result<Built, String>;

/// The trackers dispatched through [`Tracker`], but TorrentPotato and the Torrent RSS Feeds
/// (built at their feed's URL): each one's spec, the least time between two requests (the
/// tracker's own limit, as Prowlarr's implementation keeps it) and how it is made.
const BUILT: &[(&Spec, Duration, Build)] = &[
    (&gazellegames::SPEC, gazellegames::SPACING, |b, g| {
        Ok(Built::GazelleGames(gazellegames::GazelleGames::new(b, g)?))
    }),
    (&myanonamouse::SPEC, myanonamouse::SPACING, |b, g| Ok(Built::MyAnonamouse(myanonamouse::MyAnonamouse::new(b, g)))),
    (&headphones::SPEC, headphones::SPACING, |b, g| Ok(Built::Headphones(headphones::Headphones::new(b, g)))),
    (&nzbindex::SPEC, nzbindex::SPACING, |b, g| Ok(Built::NzbIndex(nzbindex::NzbIndex::new(b, g)))),
    (&shazbat::SPEC, shazbat::SPACING, |b, g| Ok(Built::Shazbat(shazbat::Shazbat::new(b, g)?))),
    (&torrentscsv::SPEC, torrentscsv::SPACING, |b, g| Ok(Built::TorrentsCsv(torrentscsv::TorrentsCsv::new(b, g)))),
    (&knaben::SPEC, knaben::SPACING, |b, g| Ok(Built::Knaben(knaben::Knaben::new(b, g)))),
    (&toloka::SPEC, toloka::SPACING, |b, g| Ok(Built::Toloka(toloka::Toloka::new(b, g)))),
    (&rutracker::SPEC, rutracker::SPACING, |b, g| Ok(Built::RuTracker(rutracker::RuTracker::new(b, g)))),
    (&anidub::SPEC, anidub::SPACING, |b, g| Ok(Built::Anidub(anidub::Anidub::new(b, g)))),
    (&lostfilm::SPEC, lostfilm::SPACING, |b, g| Ok(Built::LostFilm(lostfilm::LostFilm::new(b, g)?))),
    (&anilibria::SPEC, anilibria::SPACING, |b, g| Ok(Built::Anilibria(anilibria::Anilibria::new(b, g)))),
    (&audiobookbay::SPEC, audiobookbay::SPACING, |b, _| Ok(Built::AudioBookBay(audiobookbay::AudioBookBay::new(b)))),
    (&mejortorrent::SPEC, mejortorrent::SPACING, |b, g| Ok(Built::MejorTorrent(mejortorrent::MejorTorrent::new(b, g)))),
    (&dontorrent::SPEC, dontorrent::SPACING, |b, g| Ok(Built::DonTorrent(dontorrent::DonTorrent::new(b, g)))),
    (&tamilmv::SPEC, tamilmv::SPACING, |b, g| Ok(Built::TamilMv(tamilmv::TamilMv::new(b, g)))),
    (&subsplease::SPEC, subsplease::SPACING, |b, g| Ok(Built::SubsPlease(subsplease::SubsPlease::new(b, g)))),
    (&anidex::SPEC, anidex::SPACING, |b, g| Ok(Built::Anidex(anidex::Anidex::new(b, g)))),
    (&bakabt::SPEC, bakabt::SPACING, |b, g| Ok(Built::BakaBt(bakabt::BakaBt::new(b, g)))),
    (&avistaz::AVISTAZ.spec, avistaz::SPACING, |b, g| {
        Ok(Built::AvistaZ(avistaz::AvistaZ::new(&avistaz::AVISTAZ, b, g)))
    }),
    (&avistaz::CINEMAZ.spec, avistaz::SPACING, |b, g| {
        Ok(Built::AvistaZ(avistaz::AvistaZ::new(&avistaz::CINEMAZ, b, g)))
    }),
    (&avistaz::PRIVATEHD.spec, avistaz::SPACING, |b, g| {
        Ok(Built::AvistaZ(avistaz::AvistaZ::new(&avistaz::PRIVATEHD, b, g)))
    }),
    (&avistaz::EXOTICAZ.spec, avistaz::SPACING, |b, g| {
        Ok(Built::AvistaZ(avistaz::AvistaZ::new(&avistaz::EXOTICAZ, b, g)))
    }),
    (&avistaz::ANIMEZ.spec, avistaz::SPACING, |b, g| Ok(Built::AvistaZ(avistaz::AvistaZ::new(&avistaz::ANIMEZ, b, g)))),
    (&ptp::SPEC, ptp::SPACING, |b, g| Ok(Built::Ptp(ptp::Ptp::new(b, g)))),
    (&btn::SPEC, btn::SPACING, |b, g| Ok(Built::Btn(btn::Btn::new(b, g)))),
    (&hdbits::SPEC, hdbits::SPACING, |b, g| Ok(Built::HdBits(hdbits::HdBits::new(b, g)))),
    (&beyondhd::SPEC, beyondhd::SPACING, |b, g| Ok(Built::BeyondHd(beyondhd::BeyondHd::new(b, g)))),
    (&filelist::SPEC, filelist::SPACING, |b, g| Ok(Built::FileList(filelist::FileList::new(b, g)))),
    (&iptorrents::SPEC, iptorrents::SPACING, |b, g| Ok(Built::IpTorrents(iptorrents::IpTorrents::new(b, g)))),
    (&torrentday::SPEC, torrentday::SPACING, |b, g| Ok(Built::TorrentDay(torrentday::TorrentDay::new(b, g)))),
    (&animebytes::SPEC, animebytes::SPACING, |b, g| Ok(Built::AnimeBytes(animebytes::AnimeBytes::new(b, g)))),
    (&nebulance::SPEC, nebulance::SPACING, |b, g| Ok(Built::Nebulance(nebulance::Nebulance::new(b, g)))),
    (&mteamtp::SPEC, mteamtp::SPACING, |b, g| Ok(Built::MTeamTp(mteamtp::MTeamTp::new(b, g)?))),
    (&simurg::SPEC, simurg::SPACING, |b, g| Ok(Built::Simurg(simurg::Simurg::new(b, g)?))),
    (&libble::SPEC, libble::SPACING, |b, g| Ok(Built::Libble(libble::Libble::new(b, g)))),
    (&hdtorrents::SPEC, hdtorrents::SPACING, |b, g| Ok(Built::HdTorrents(hdtorrents::HdTorrents::new(b, g)))),
    (&speedcd::SPEC, speedcd::SPACING, |b, g| Ok(Built::SpeedCd(speedcd::SpeedCd::new(b, g)))),
    (&xspeeds::SPEC, xspeeds::SPACING, |b, g| Ok(Built::XSpeeds(xspeeds::XSpeeds::new(b, g)))),
    (&torrentbytes::SPEC, torrentbytes::SPACING, |b, g| Ok(Built::TorrentBytes(torrentbytes::TorrentBytes::new(b, g)))),
    (&revolutiontt::SPEC, revolutiontt::SPACING, |b, g| Ok(Built::RevolutionTt(revolutiontt::RevolutionTt::new(b, g)))),
    (&bithdtv::SPEC, bithdtv::SPACING, |b, g| Ok(Built::BitHdtv(bithdtv::BitHdtv::new(b, g)))),
    (&pixelhd::SPEC, pixelhd::SPACING, |b, g| Ok(Built::PixelHd(pixelhd::PixelHd::new(b, g)))),
    (&scenehd::SPEC, scenehd::SPACING, |b, g| Ok(Built::SceneHd(scenehd::SceneHd::new(b, g)))),
    (&torrentsyndikat::SPEC, torrentsyndikat::SPACING, |b, g| {
        Ok(Built::TorrentSyndikat(torrentsyndikat::TorrentSyndikat::new(b, g)))
    }),
    (&torrentnetwork::SPEC, torrentnetwork::SPACING, |b, g| {
        Ok(Built::TorrentNetwork(torrentnetwork::TorrentNetwork::new(b, g)))
    }),
    (&norbits::SPEC, norbits::SPACING, |b, g| Ok(Built::NorBits(norbits::NorBits::new(b, g)))),
    (&immortalseed::SPEC, immortalseed::SPACING, |b, g| Ok(Built::ImmortalSeed(immortalseed::ImmortalSeed::new(b, g)))),
    (&pretome::SPEC, pretome::SPACING, |b, g| Ok(Built::PreToMe(pretome::PreToMe::new(b, g)))),
    (&uniotaku::SPEC, uniotaku::SPACING, |b, g| Ok(Built::Uniotaku(uniotaku::Uniotaku::new(b, g)))),
    (&greatposterwall::SPEC, greatposterwall::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::GreatPosterWall, b, g)?))
    }),
    (&secretcinema::SPEC, greatposterwall::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::SecretCinema, b, g)?))
    }),
    (&dicmusic::SPEC, greatposterwall::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::DicMusic, b, g)?))
    }),
    (&brokenstones::SPEC, greatposterwall::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::BrokenStones, b, g)?))
    }),
    (&desigaane::SPEC, greatposterwall::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::DesiGaane, b, g)?))
    }),
    (&alpharatio::SPEC, alpharatio::SPACING, |b, g| {
        Ok(Built::GreatPosterWall(greatposterwall::GreatPosterWall::new(greatposterwall::Kind::AlphaRatio, b, g)?))
    }),
    (&redacted::REDACTED.spec, redacted::SPACING, |b, g| {
        Ok(Built::Redacted(redacted::Redacted::new(&redacted::REDACTED, b, g)?))
    }),
    (&redacted::ORPHEUS.spec, redacted::SPACING, |b, g| {
        Ok(Built::Redacted(redacted::Redacted::new(&redacted::ORPHEUS, b, g)?))
    }),
    (&speedapp::SPEEDAPP.spec, speedapp::SPEEDAPP.spacing, |b, g| {
        Ok(Built::SpeedApp(speedapp::SpeedApp::new(&speedapp::SPEEDAPP, b, g)))
    }),
    (&speedapp::RETROFLIX.spec, speedapp::RETROFLIX.spacing, |b, g| {
        Ok(Built::SpeedApp(speedapp::SpeedApp::new(&speedapp::RETROFLIX, b, g)))
    }),
];

/// The steps of a search or grab that never logs in, given the indexer's session to read (its
/// cookies) and to keep values in (a passkey, a rotated cookie); [`TrackerRun::NoLogin`] runs them.
pub(crate) trait Steps {
    fn step(&mut self, session: &mut Session) -> Step;
    fn feed(&mut self, session: &mut Session, response: Response);
    fn failed(&self) -> bool;
    /// As [`Run::alongside`].
    fn alongside(&mut self) -> Vec<Request> {
        Vec::new()
    }
    /// As [`Run::alongside_spacing`].
    fn alongside_spacing(&self) -> Duration {
        Duration::ZERO
    }
    /// As [`NativeRun::refusal`].
    fn refusal(&self) -> Option<&str> {
        None
    }
}

one_of! { $ each_login
    /// The runs of a [`Tracker`] that log in when their login is due.
    enum LoginRun<'a> {
        AnidubSearch(anidub::SearchRun<'a>),
        AvistaZSearch(avistaz::SearchRun<'a>),
        AvistaZGrab(avistaz::GrabRun<'a>),
        BakaBtSearch(bakabt::SearchRun<'a>),
        LostFilmSearch(lostfilm::SearchRun<'a>),
        RuTrackerSearch(rutracker::SearchRun<'a>),
        ShazbatSearch(shazbat::SearchRun<'a>),
        TolokaSearch(toloka::SearchRun<'a>),
        GreatPosterWallSearch(greatposterwall::SearchRun<'a>),
        GreatPosterWallGrab(greatposterwall::GrabRun<'a>),
        LibbleSearch(libble::SearchRun<'a>),
        HdTorrentsSearch(hdtorrents::SearchRun<'a>),
        SpeedCdSearch(speedcd::SearchRun<'a>),
        XSpeedsSearch(xspeeds::SearchRun<'a>),
        TorrentBytesSearch(torrentbytes::SearchRun<'a>),
        RevolutionTtSearch(revolutiontt::SearchRun<'a>),
        SpeedAppSearch(speedapp::SearchRun<'a>),
        SpeedAppGrab(speedapp::GrabRun<'a>),
        TorrentNetworkSearch(torrentnetwork::SearchRun<'a>),
        TorrentNetworkGrab(torrentnetwork::GrabRun<'a>),
        NorBitsSearch(norbits::SearchRun<'a>),
        ImmortalSeedSearch(immortalseed::SearchRun<'a>),
        PreToMeSearch(pretome::SearchRun<'a>),
        UniotakuSearch(uniotaku::SearchRun<'a>),
    }
}

one_of! { $ each_steps
    /// The runs of a [`Tracker`] that never log in.
    enum StepsRun<'a> {
        AnidexSearch(anidex::SearchRun<'a>),
        AnidubGrab(anidub::GrabRun),
        AnilibriaSearch(anilibria::SearchRun<'a>),
        AudioBookBaySearch(audiobookbay::SearchRun<'a>),
        AudioBookBayGrab(audiobookbay::GrabRun),
        BakaBtGrab(bakabt::GrabRun<'a>),
        BeyondHdSearch(beyondhd::SearchRun<'a>),
        BtnSearch(btn::SearchRun<'a>),
        DonTorrentSearch(dontorrent::SearchRun<'a>),
        DonTorrentGrab(dontorrent::GrabRun),
        GazelleGamesSearch(gazellegames::SearchRun<'a>),
        GazelleGamesGrab(gazellegames::GrabRun<'a>),
        HdBitsSearch(hdbits::SearchRun<'a>),
        HeadphonesSearch(headphones::SearchRun<'a>),
        IpTorrentsGrab(iptorrents::GrabRun<'a>),
        KnabenSearch(knaben::SearchRun<'a>),
        MejorTorrentSearch(mejortorrent::SearchRun<'a>),
        MejorTorrentGrab(mejortorrent::GrabRun),
        MyAnonamouseSearch(myanonamouse::SearchRun<'a>),
        NzbIndexSearch(nzbindex::SearchRun<'a>),
        PtpSearch(ptp::SearchRun<'a>),
        PtpGrab(ptp::GrabRun<'a>),
        RuTrackerGrab(rutracker::GrabRun),
        ShazbatGrab(shazbat::GrabRun),
        SubsPleaseSearch(subsplease::SearchRun<'a>),
        TamilMvSearch(tamilmv::SearchRun<'a>),
        TolokaGrab(toloka::GrabRun),
        TorrentPotatoSearch(torrentpotato::SearchRun<'a>),
        TorrentsCsvSearch(torrentscsv::SearchRun<'a>),
        FileListSearch(filelist::SearchRun<'a>),
        IpTorrentsSearch(iptorrents::SearchRun<'a>),
        TorrentDaySearch(torrentday::SearchRun<'a>),
        AnimeBytesSearch(animebytes::SearchRun<'a>),
        TorrentRssSearch(torrentrss::SearchRun<'a>),
        NebulanceSearch(nebulance::SearchRun<'a>),
        MTeamTpSearch(mteamtp::SearchRun<'a>),
        MTeamTpGrab(mteamtp::GrabRun<'a>),
        RedactedSearch(redacted::SearchRun<'a>),
        RedactedGrab(redacted::GrabRun<'a>),
        SimurgSearch(simurg::SearchRun<'a>),
        SimurgGrab(simurg::GrabRun<'a>),
        LibbleGrab(libble::GrabRun<'a>),
        HdTorrentsGrab(hdtorrents::GrabRun<'a>),
        SpeedCdGrab(speedcd::GrabRun<'a>),
        XSpeedsGrab(xspeeds::GrabRun<'a>),
        BitHdtvSearch(bithdtv::SearchRun<'a>),
        PixelHdSearch(pixelhd::SearchRun<'a>),
        SceneHdSearch(scenehd::SearchRun<'a>),
        TorrentSyndikatSearch(torrentsyndikat::SearchRun<'a>),
        UniotakuGrab(uniotaku::GrabRun<'a>),
    }
}

impl Run for LoginRun<'_> {
    fn step(&mut self) -> Step {
        each_login!(self, r => r.step())
    }
    fn feed(&mut self, response: Response) {
        each_login!(self, r => r.feed(response))
    }
    fn alongside(&mut self) -> Vec<Request> {
        each_login!(self, r => r.alongside())
    }
    fn alongside_spacing(&self) -> Duration {
        each_login!(self, r => r.alongside_spacing())
    }
    fn login_due(&self) -> bool {
        each_login!(self, r => r.login_due())
    }
    fn logging_in(&self) -> bool {
        each_login!(self, r => r.logging_in())
    }
    fn adopt_session(&mut self, session: Session) {
        each_login!(self, r => r.adopt_session(session))
    }
    fn session(&self) -> &Session {
        each_login!(self, r => r.session())
    }
    fn failed(&self) -> bool {
        each_login!(self, r => r.failed())
    }
    fn login_429_is_limit(&self) -> bool {
        each_login!(self, r => r.login_429_is_limit())
    }
}

impl Steps for StepsRun<'_> {
    fn step(&mut self, session: &mut Session) -> Step {
        each_steps!(self, r => r.step(session))
    }
    fn feed(&mut self, session: &mut Session, response: Response) {
        each_steps!(self, r => r.feed(session, response))
    }
    fn failed(&self) -> bool {
        each_steps!(self, r => r.failed())
    }
    fn alongside(&mut self) -> Vec<Request> {
        each_steps!(self, r => r.alongside())
    }
    fn alongside_spacing(&self) -> Duration {
        each_steps!(self, r => r.alongside_spacing())
    }
    fn refusal(&self) -> Option<&str> {
        each_steps!(self, r => r.refusal())
    }
}

/// A search or grab of a [`Tracker`]. One type for all trackers' runs, so that what a run
/// without a login answers is written once rather than per run type.
pub(crate) enum TrackerRun<'a> {
    /// A run that logs in when its login is due.
    Login(LoginRun<'a>),
    /// A run that never logs in, with the indexer's session.
    NoLogin(StepsRun<'a>, &'a mut Session),
}

impl<'a> TrackerRun<'a> {
    pub(crate) fn login(run: impl Into<LoginRun<'a>>) -> TrackerRun<'a> {
        TrackerRun::Login(run.into())
    }
    pub(crate) fn no_login(run: impl Into<StepsRun<'a>>, session: &'a mut Session) -> TrackerRun<'a> {
        TrackerRun::NoLogin(run.into(), session)
    }
    fn refusal(&self) -> Option<&str> {
        match self {
            TrackerRun::Login(_) => None,
            TrackerRun::NoLogin(r, _) => r.refusal(),
        }
    }
}

impl Run for TrackerRun<'_> {
    fn step(&mut self) -> Step {
        match self {
            TrackerRun::Login(r) => r.step(),
            TrackerRun::NoLogin(r, s) => r.step(s),
        }
    }
    fn feed(&mut self, response: Response) {
        match self {
            TrackerRun::Login(r) => r.feed(response),
            TrackerRun::NoLogin(r, s) => r.feed(s, response),
        }
    }
    fn alongside(&mut self) -> Vec<Request> {
        match self {
            TrackerRun::Login(r) => r.alongside(),
            TrackerRun::NoLogin(r, _) => r.alongside(),
        }
    }
    fn alongside_spacing(&self) -> Duration {
        match self {
            TrackerRun::Login(r) => r.alongside_spacing(),
            TrackerRun::NoLogin(r, _) => r.alongside_spacing(),
        }
    }
    fn login_due(&self) -> bool {
        matches!(self, TrackerRun::Login(r) if r.login_due())
    }
    fn logging_in(&self) -> bool {
        matches!(self, TrackerRun::Login(r) if r.logging_in())
    }
    fn adopt_session(&mut self, session: Session) {
        match self {
            TrackerRun::Login(r) => r.adopt_session(session),
            TrackerRun::NoLogin(..) => panic!("no login to adopt: the run never logs in"),
        }
    }
    fn session(&self) -> &Session {
        match self {
            TrackerRun::Login(r) => r.session(),
            TrackerRun::NoLogin(_, s) => s,
        }
    }
    fn failed(&self) -> bool {
        match self {
            TrackerRun::Login(r) => r.failed(),
            TrackerRun::NoLogin(r, _) => r.failed(),
        }
    }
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
            let mut tracker = torrentrss::TorrentRss::new(feed.to_string(), get)?;
            tracker.spec = spec;
            return Ok(Native { spec, spacing: torrentrss::SPACING, tracker: Built::TorrentRss(tracker) });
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
            return Ok(Native { spec, spacing: torrentpotato::SPACING, tracker: Built::TorrentPotato(tracker) });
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
            Some(&(spec, spacing, build)) => build(base, &get).map(|tracker| Native { spec, spacing, tracker }),
            None => unreachable!("every tracker of TRACKERS is built here"),
        }
    }

    pub fn spec(&self) -> &'static Spec {
        self.spec
    }

    /// The caps the tracker answers with (Prowlarr's for it).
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

    /// The base URL, with a trailing slash.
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

    /// Start a search on `session` (the indexer's, which a login changes).
    pub fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> NativeRun<'a> {
        NativeRun(Box::new(self.tracker.search(session, query, clock)))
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
        self.tracker.captcha(session, clock).map(|run| NativeRun(Box::new(run)))
    }

    /// Start a grab of `link` on `session`, for a tracker whose files need its session (AnimeZ's
    /// token); none for one whose files are fetched as linked (the caller does that).
    pub fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<NativeRun<'a>> {
        self.tracker.grab(session, link).map(|run| NativeRun(Box::new(run)))
    }
}

/// A native tracker's search or grab in progress; driven as a definition's ([`Run`]).
pub struct NativeRun<'a>(pub(crate) Box<TrackerRun<'a>>);

impl NativeRun<'_> {
    /// Why Prowlarr would refuse to add the indexer, from the answer the search just read (a
    /// Torrent RSS Feed's checks of its feed): for the test before an add; none for every
    /// other tracker.
    pub fn refusal(&self) -> Option<&str> {
        self.0.refusal()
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
