//! GazelleGames, the private games tracker, whose JSON API Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/GazelleGames.cs` speaks (read as data, the custom-code rule; not the
//! Gazelle base); the site was not visited. Checked against Prowlarr in the mock: goldens
//! `native/gazellegames.json` and `gazellegames-clock.json` (`cargo xt compare native
//! gazellegames`), replayed by `compare_native::replay`.
//!
//! - No login: every request to the API carries the key, trimmed, as `X-API-Key` (files go
//!   without it: their link has the passkey).
//! - The passkey: asked at `api.php?request=quick_user` (`{"status": "success", "response":
//!   {"passkey": ..}}`, any status 2xx and type) by the test, and by a search or grab when none
//!   is kept; kept in the session (EXPLAINED `gazellegames-passkey`: Prowlarr keeps the add's
//!   in the settings for good and its test of a saved indexer changes nothing).
//! - Search: `GET api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time
//!   &order_way=desc[&searchstr=..|&groupname=..][&artistcheck[]=<platform>..][&freetorrent=1]
//!   [&sizesmall=<MiB>][&sizeslarge=<MiB>]`: the term sanitized, its dots spaces; each mapped
//!   platform (the numbered categories asked as none); every search mode the same, a parameter
//!   other than the term asks nothing (the caps); no pages (an offset asks nothing).
//! - Answer: a status other than 200 (a 401 asked once more) or a type without
//!   `application/json` fails; a `status` other than `success` or a `response` that is no
//!   object is no releases. Groups by id, their torrents by id, read as Newtonsoft's `ToObject`
//!   converts them ([`Newton`]); only `TorrentType` `Torrent`; newest first, the whole answer.
//!   A group or torrent that cannot be read is left out (`rows-left-out`; Prowlarr fails the
//!   search).
//! - Grab: the file at `torrents.php?action=download&id=<id>&authkey=prowlarr&torrent_pass=..`,
//!   redirects followed.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id, wanted};
use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::lenient::{parse_int32, parse_int64};
use crate::newton::{Fields, Item, ListOf, Newton};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "apikey",
        label: "API Key",
        kind: SettingKind::Password,
        help: "API Key from the Site (Found in Settings => Access Settings)",
        required: true,
        default: "",
    },
    Setting {
        name: "searchGroupNames",
        label: "Search Group Names",
        kind: SettingKind::Checkbox,
        help: "Search releases by group names",
        required: false,
        default: "false",
    },
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech releases only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "gazellegames",
    name: "GazelleGames",
    implementation: "GazelleGames",
    description: "GazelleGames (GGn) is a Private Torrent Tracker for GAMES",
    language: "en-US",
    links: &["https://gazellegames.net/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "gazellegames-passkey",
        "gazellegames-out-of-range",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// The least time between two requests (Prowlarr's default rate limit).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

/// The session entry the passkey is kept in (never sent: the site takes no cookie).
pub(crate) const PASSKEY_KEPT_AS: &str = "dredgr:ggn-passkey";

/// Prowlarr's `MinimumSeedTime`: 80 hours.
const SEED_TIME: u64 = 288_000;

/// Prowlarr's words for a passkey the user's data does not give.
const NO_PASSKEY: &str = "Failed to authenticate with GazelleGames.";

/// The site's categories, in Prowlarr's order: the platform (its name, also the mapping's
/// description; a group's `Artists`) or the torrent's numbered category, the standard category.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("Mac", 1090, "Mac"),
    ("iOS", 4060, "iOS"),
    ("Apple Bandai Pippin", 1090, "Apple Bandai Pippin"),
    ("Apple II", 1090, "Apple II"),
    ("Android", 4070, "Android"),
    ("DOS", 4050, "DOS"),
    ("Windows", 4050, "Windows"),
    ("Xbox", 1040, "Xbox"),
    ("Xbox 360", 1050, "Xbox 360"),
    ("Game Boy", 1090, "Game Boy"),
    ("Game Boy Advance", 1090, "Game Boy Advance"),
    ("Game Boy Color", 1090, "Game Boy Color"),
    ("NES", 1090, "NES"),
    ("Nintendo 64", 1090, "Nintendo 64"),
    ("Nintendo 3DS", 1090, "Nintendo 3DS"),
    ("New Nintendo 3DS", 1090, "New Nintendo 3DS"),
    ("Nintendo DS", 1010, "Nintendo DS"),
    ("Nintendo GameCube", 1090, "Nintendo GameCube"),
    ("Pokemon Mini", 1090, "Pokemon Mini"),
    ("SNES", 1090, "SNES"),
    ("Switch", 1090, "Switch"),
    ("Switch 2", 1090, "Switch 2"),
    ("Virtual Boy", 1090, "Virtual Boy"),
    ("Wii", 1030, "Wii"),
    ("Wii U", 1130, "Wii U"),
    ("PlayStation 1", 1090, "PlayStation 1"),
    ("PlayStation 2", 1090, "PlayStation 2"),
    ("PlayStation 3", 1080, "PlayStation 3"),
    ("PlayStation 4", 1180, "PlayStation 4"),
    ("PlayStation Portable", 1020, "PlayStation Portable"),
    ("PlayStation Vita", 1120, "PlayStation Vita"),
    ("Dreamcast", 1090, "Dreamcast"),
    ("Game Gear", 1090, "Game Gear"),
    ("Master System", 1090, "Master System"),
    ("Mega Drive", 1090, "Mega Drive"),
    ("Pico", 1090, "Pico"),
    ("Saturn", 1090, "Saturn"),
    ("SG-1000", 1090, "SG-1000"),
    ("Atari 2600", 1090, "Atari 2600"),
    ("Atari 5200", 1090, "Atari 5200"),
    ("Atari 7800", 1090, "Atari 7800"),
    ("Atari Jaguar", 1090, "Atari Jaguar"),
    ("Atari Lynx", 1090, "Atari Lynx"),
    ("Atari ST", 1090, "Atari ST"),
    ("Amstrad CPC", 1090, "Amstrad CPC"),
    ("Bandai WonderSwan", 1090, "Bandai WonderSwan"),
    ("Bandai WonderSwan Color", 1090, "Bandai WonderSwan Color"),
    ("Commodore 64", 1090, "Commodore 64"),
    ("Commodore 128", 1090, "Commodore 128"),
    ("Commodore Amiga", 1090, "Commodore Amiga"),
    ("Amiga CD32", 1090, "Amiga CD32"),
    ("Commodore Plus-4", 1090, "Commodore Plus-4"),
    ("Commodore VIC-20", 1090, "Commodore VIC-20"),
    ("NEC PC-98", 1090, "NEC PC-98"),
    ("NEC PC-FX", 1090, "NEC PC-FX"),
    ("NEC SuperGrafx", 1090, "NEC SuperGrafx"),
    ("NEC TurboGrafx-16", 1090, "NEC TurboGrafx-16"),
    ("ZX Spectrum", 1090, "ZX Spectrum"),
    ("MSX", 1090, "MSX"),
    ("MSX 2", 1090, "MSX 2"),
    ("Game.com", 1090, "Game.com"),
    ("Gizmondo", 1090, "Gizmondo"),
    ("V.Smile", 1090, "V.Smile"),
    ("CreatiVision", 1090, "CreatiVision"),
    ("Board Game", 1090, "Board Game"),
    ("Card Game", 1090, "Card Game"),
    ("Miniature Wargames", 1090, "Miniature Wargames"),
    ("Pen and Paper RPG", 1090, "Pen and Paper RPG"),
    ("3DO", 1090, "3DO"),
    ("Casio Loopy", 1090, "Casio Loopy"),
    ("Casio PV-1000", 1090, "Casio PV-1000"),
    ("Colecovision", 1090, "Colecovision"),
    ("Emerson Arcadia 2001", 1090, "Emerson Arcadia 2001"),
    ("Entex Adventure Vision", 1090, "Entex Adventure Vision"),
    ("Epoch Super Casette Vision", 1090, "Epoch Super Casette Vision"),
    ("Fairchild Channel F", 1090, "Fairchild Channel F"),
    ("Funtech Super Acan", 1090, "Funtech Super Acan"),
    ("GamePark GP32", 1090, "GamePark GP32"),
    ("General Computer Vectrex", 1090, "General Computer Vectrex"),
    ("Interactive DVD", 1090, "Interactive DVD"),
    ("Linux", 1090, "Linux"),
    ("Hartung Game Master", 1090, "Hartung Game Master"),
    ("Magnavox-Phillips Odyssey", 1090, "Magnavox-Phillips Odyssey"),
    ("Mattel Intellivision", 1090, "Mattel Intellivision"),
    ("Memotech MTX", 1090, "Memotech MTX"),
    ("Miles Gordon Sam Coupe", 1090, "Miles Gordon Sam Coupe"),
    ("Nokia N-Gage", 1090, "Nokia N-Gage"),
    ("Oculus Quest", 1090, "Oculus Quest"),
    ("Ouya", 1090, "Ouya"),
    ("Philips Videopac+", 1090, "Philips Videopac+"),
    ("Philips CD-i", 1090, "Philips CD-i"),
    ("Phone/PDA", 1090, "Phone/PDA"),
    ("RCA Studio II", 1090, "RCA Studio II"),
    ("Sharp X1", 1090, "Sharp X1"),
    ("Sharp X68000", 1090, "Sharp X68000"),
    ("SNK Neo Geo", 1090, "SNK Neo Geo"),
    ("SNK Neo Geo Pocket", 1090, "SNK Neo Geo Pocket"),
    ("Taito Type X", 1090, "Taito Type X"),
    ("Tandy Color Computer", 1090, "Tandy Color Computer"),
    ("Tangerine Oric", 1090, "Tangerine Oric"),
    ("Thomson MO5", 1090, "Thomson MO5"),
    ("Watara Supervision", 1090, "Watara Supervision"),
    ("Retro - Other", 1090, "Retro - Other"),
    ("1", 4050, "Games"),
    ("2", 4010, "Applications"),
    ("3", 7020, "E-Books"),
    ("4", 3050, "OST"),
];

#[derive(Debug)]
pub struct GazelleGames {
    pub(crate) base: String,
    /// The key, trimmed (observed `key-spaces`).
    key: String,
    group_names: bool,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl GazelleGames {
    /// Refused: a key with characters outside ASCII, which a request header cannot carry (a
    /// blank key is refused as required, observed `add-none`, `add-blank`).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<GazelleGames, String> {
        let key = get("apikey").trim().to_string();
        if !key.is_ascii() {
            return Err(
                "GazelleGames: setting apikey has characters outside ASCII, which a request header cannot carry".into(),
            );
        }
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
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Ok(GazelleGames {
            base,
            key,
            group_names: get("searchGroupNames") == "true",
            freeleech: get("freeleechOnly") == "true",
            caps,
        })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.key.as_str()];
        s.retain(|x| !x.is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a parameter the caps lack, a
    /// category the site lacks, an offset: observed `modes-b`, `cats-b`, `paging`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || q.offset.is_some_and(|o| o > 0) {
            return None;
        }
        let mut url = format!("{}api.php?", self.base);
        for (k, v) in [
            ("request", "search"),
            ("search_type", "torrents"),
            ("empty_groups", "filled"),
            ("order_by", "time"),
            ("order_way", "desc"),
        ] {
            push_pair(&mut url, k, v);
        }
        // Dots are spaces (observed `q-dots`, `group-names`).
        let term = term::sanitized(q.q.as_deref().unwrap_or("")).replace('.', " ");
        if !term.trim().is_empty() {
            push_pair(&mut url, if self.group_names { "groupname" } else { "searchstr" }, term.trim());
        }
        // The platforms; the numbered categories are not asked (observed `cats-a` `books`).
        for c in self.caps.map.tracker_categories(&q.categories) {
            if !c.bytes().all(|b| b.is_ascii_digit()) {
                url.push_str("&artistcheck[]=");
                dredgr_engine::filter::push_url_encoded(&c, &mut url);
            }
        }
        if self.freeleech {
            push_pair(&mut url, "freetorrent", "1");
        }
        // In MiB, when one or more (observed `sizes`).
        for (k, v) in [("sizesmall", q.minsize), ("sizeslarge", q.maxsize)] {
            if let Some(mib) = v.map(|b| b / 1024 / 1024).filter(|&m| m > 0) {
                push_pair(&mut url, k, &mib.to_string());
            }
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match (&url, kept_passkey(session)) {
            (None, _) => State::Done,
            (Some(_), None) => State::AskUser,
            (Some(_), Some(_)) => State::Ask,
        };
        SearchRun {
            t: self,
            session,
            url,
            state,
            asked_401: false,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        let state = if link.ends_with("&torrent_pass=") && kept_passkey(session).is_none() {
            State::AskUser
        } else {
            State::Ask
        };
        GrabRun { t: self, session, url: link.to_string(), state, hops: 0, result: None }
    }

    /// A request to the API, with the key.
    fn api(&self, url: String) -> Request {
        let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
        if !self.key.is_empty() {
            headers.push(("X-API-Key".into(), self.key.clone()));
        }
        Request { method: Method::Get, url, headers, body: None }
    }

    fn user_request(&self) -> Request {
        self.api(format!("{}api.php?request=quick_user", self.base))
    }
}

/// The passkey the session keeps.
fn kept_passkey(session: &Session) -> Option<&str> {
    session.cookies().iter().find(|(n, v)| n == PASSKEY_KEPT_AS && !v.is_empty()).map(|(_, v)| v.as_str())
}

/// The session as the test starts it: the passkey forgotten, so the test asks for it as
/// Prowlarr's does (observed `passkey-reset`).
pub(crate) fn forget_passkey(session: &mut Session) {
    let rest: Vec<(String, String)> = session.cookies().iter().filter(|(n, _)| n != PASSKEY_KEPT_AS).cloned().collect();
    session.clear();
    for (n, v) in rest {
        session.set(&n, &v);
    }
}

/// The user's data read for the passkey: kept trimmed (EXPLAINED `gazellegames-passkey`).
/// Any status other than 2xx fails as the site's (observed `user-401`, `user-500`); an answer
/// that is not the user's data with a passkey fails as Prowlarr words it (`user-*`): its type
/// not looked at (`user-html-json`), the status exactly `success` (`user-status-upper`), the
/// keys without case (`user-keys-upper`), a number a text (`user-passkey-number`).
fn read_passkey(resp: &Response) -> Result<String, SearchError> {
    if !(200..=299).contains(&resp.status) {
        return Err(SearchError::Login(LoginError::Status(resp.status)));
    }
    let refused = || SearchError::Login(LoginError::Rejected(NO_PASSKEY.into()));
    let Ok(Item::Is(answer)) =
        crate::strict::from_slice_newtonsoft::<Item<UserAnswer>>(&resp.body, resp.header("content-type").unwrap_or(""))
    else {
        return Err(refused());
    };
    if answer.status.text("status").ok().flatten().as_deref() != Some("success") {
        return Err(refused());
    }
    let Item::Is(user) = answer.response else { return Err(refused()) };
    match user.passkey.text("passkey") {
        Ok(Some(p)) if !p.trim().is_empty() => Ok(p.trim().to_string()),
        _ => Err(refused()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    AskUser,
    WaitUser,
    Ask,
    Wait,
    Done,
}

/// A search in progress: the passkey first when none is kept, then the search (a 401 asked
/// once more, observed `e401`; a 5xx asked three times by the transport, `e500`; a redirect
/// fails, `redirect-login`).
pub struct SearchRun<'a> {
    t: &'a GazelleGames,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    asked_401: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::AskUser => {
                self.state = State::WaitUser;
                Step::Request(self.t.user_request())
            }
            State::Ask => {
                self.state = State::Wait;
                Step::Request(self.t.api(self.url.clone().unwrap_or_default()))
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait | State::WaitUser => panic!("GazelleGames: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::WaitUser => match read_passkey(&resp) {
                Ok(p) => {
                    self.session.set(PASSKEY_KEPT_AS, &p);
                    self.state = State::Ask;
                }
                Err(e) => {
                    self.state = State::Done;
                    self.result = Some(Err(e));
                }
            },
            State::Wait => {
                self.state = State::Done;
                self.result = Some(match resp.status {
                    401 if !self.asked_401 => {
                        self.asked_401 = true;
                        self.state = State::Ask;
                        return;
                    }
                    200 => read(self.t, &resp, kept_passkey(self.session).unwrap_or(""), &self.categories, &self.clock),
                    s => Err(SearchError::Status(s)),
                });
            }
            _ => panic!("GazelleGames: an answer nobody asked for"),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    pub fn session(&self) -> &Session {
        self.session
    }
}

/// Redirects a grab follows before it fails.
const MAX_REDIRECTS: u32 = 4;

/// A grab in progress: the passkey first for a link written without one (none was kept), then
/// the file, without the key, redirects followed (observed `grab-redirect`, `grab-magnet`).
pub struct GrabRun<'a> {
    t: &'a GazelleGames,
    session: &'a mut Session,
    url: String,
    state: State,
    hops: u32,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::AskUser => {
                self.state = State::WaitUser;
                Step::Request(self.t.user_request())
            }
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None })
            }
            State::Done => match self.result.take() {
                Some(Ok(g)) => {
                    Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }))
                }
                Some(Err(e)) => Step::Done(Err(e)),
                None => Step::Done(Err(SearchError::Status(0))),
            },
            State::Wait | State::WaitUser => panic!("GazelleGames: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::WaitUser => match read_passkey(&resp) {
                Ok(p) => {
                    self.url.push_str(&encoded(&p));
                    self.session.set(PASSKEY_KEPT_AS, &p);
                    self.state = State::Ask;
                }
                Err(e) => {
                    self.state = State::Done;
                    self.result = Some(Err(e));
                }
            },
            State::Wait => {
                self.state = State::Done;
                self.result = Some(match resp.status {
                    300..=399 => {
                        let Some(location) =
                            resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                        else {
                            self.result = Some(Err(SearchError::Status(resp.status)));
                            return;
                        };
                        if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                            Ok(Grabbed::Magnet(location))
                        } else if self.hops >= MAX_REDIRECTS {
                            Err(SearchError::Redirects(format!(
                                "the site redirected the grab more than {MAX_REDIRECTS} times"
                            )))
                        } else {
                            self.hops += 1;
                            self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                            self.state = State::Ask;
                            return;
                        }
                    }
                    200..=299 => Ok(Grabbed::File(resp)),
                    s => Err(SearchError::Status(s)),
                });
            }
            _ => panic!("GazelleGames: an answer nobody asked for"),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    pub fn session(&self) -> &Session {
        self.session
    }
}

fn encoded(v: &str) -> String {
    let mut s = String::new();
    dredgr_engine::filter::push_url_encoded(v, &mut s);
    s
}

/// A search's answer read: Prowlarr's checks, then its torrents newest first.
fn read(
    t: &GazelleGames,
    resp: &Response,
    passkey: &str,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Outcome, SearchError> {
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
        .map_err(|e| SearchError::Response(format!("GazelleGames' answer is not JSON as expected: {e}")))?;
    let Item::Is(answer) = answer else {
        return Err(SearchError::Response("GazelleGames' answer cannot be read: it is not an object".into()));
    };
    // Not `success` (as written), or a `response` that is no object: no releases (observed
    // `failure`, `status-upper`, `response-list`, `response-null`).
    let Dict::Entries(groups) = answer.response else { return Ok(Outcome::default()) };
    if answer.status.text("status").ok().flatten().as_deref() != Some("success") {
        return Ok(Outcome::default());
    }
    let mut rows = Rows::default();
    let mut page: Vec<(i64, Release, u64)> = Vec::new();
    for (key, g) in groups {
        let group = match group_of(&key, g) {
            Ok(Some(g)) => g,
            Ok(None) => continue,
            Err(why) => {
                rows.count::<()>(Err(SearchError::Row(why)))?;
                continue;
            }
        };
        // The categories of the group's platforms; none: the first torrent's own, kept for the
        // group's others (Prowlarr's, observed `rows` 1009).
        let mut categories = Vec::new();
        for name in group.platforms.iter().flatten() {
            t.caps.map.add_desc_categories(name, &mut categories, 0);
        }
        for (tkey, torrent) in group.torrents {
            if let Some(Some(x)) = rows.count(row(
                t,
                group.id,
                &group.platforms,
                group.year,
                &tkey,
                torrent,
                &mut categories,
                passkey,
                requested,
                clock,
            ))? {
                page.push(x);
            }
        }
    }
    // Newest first, ties in the site's order (a stable sort).
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    let mut releases = Releases::default();
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    rows.end(releases)
}

/// A group as Prowlarr's `GazelleGamesGroup` converts it.
struct GroupOf {
    id: i32,
    /// Its `Artists`' names (none for a null name).
    platforms: Vec<Option<String>>,
    year: Option<i32>,
    torrents: Vec<(String, Item<Torrent>)>,
}

/// A group read; none when its `Torrents` is no object (skipped, observed `torrents-null`,
/// `torrents-text`, `rows` 108); a group Prowlarr cannot read fails it (`group-*`,
/// `artists-null`, `artists-text`, `artist-object`).
fn group_of(key: &str, g: Item<Group>) -> Result<Option<GroupOf>, String> {
    let id = parse_int32(key).ok_or_else(|| format!("a group's id {key:?} is not a number"))?;
    let g = match g {
        Item::Is(g) => g,
        Item::Null => return Err(format!("group {id} is null")),
        Item::Other => return Err(format!("group {id} is not an object")),
    };
    let year = int32_or_none(g.year, "Year")?;
    let artists = match g.artists {
        ListOf::Items(a) => a,
        ListOf::Null => return Err(format!("group {id} has no `Artists`")),
        ListOf::Other => return Err(format!("group {id}'s `Artists` is not a list")),
    };
    let mut platforms = Vec::with_capacity(artists.len());
    for a in artists {
        match a {
            Item::Is(a) => {
                a.id.text("id")?;
                platforms.push(a.name.text("name")?);
            }
            _ => return Err(format!("group {id} has an artist that is not an object")),
        }
    }
    let Dict::Entries(torrents) = g.torrents else { return Ok(None) };
    Ok(Some(GroupOf { id, platforms, year, torrents }))
}

/// An `int` as `ToObject` converts it: a number rounded half to even (observed `seed-float`,
/// `seed-fraction`: 3.5 is 4), a text `int.Parse` reads, null 0; a boolean fails (`scene-bool`),
/// so does a number beyond 32 bits (`leech-big`).
fn int32(v: Newton, field: &str) -> Result<i32, String> {
    match &v {
        Newton::Float(f) => Some(f.round_ties_even())
            .filter(|r| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(r))
            .map(|r| r as i32)
            .ok_or_else(|| v.wrong(field, "a 32-bit whole number")),
        _ => v.int32(field),
    }
}

/// An `int?`: null is none.
fn int32_or_none(v: Newton, field: &str) -> Result<Option<i32>, String> {
    match v {
        Newton::Null => Ok(None),
        v => int32(v, field).map(Some),
    }
}

/// `Time` as Prowlarr reads it into a `DateTime`: a date and time read as UTC (a date alone at
/// midnight, a fraction dropped), one naming its zone in it (observed `time-*`); null or
/// missing is none (shown as of the search). A number, or a text that is no date, fails.
fn utc_time(time: &Newton) -> Result<Option<Timestamp>, String> {
    match time {
        Newton::Null => Ok(None),
        Newton::Text(text) => term::date(text, &Clock { now: Timestamp(0), zone: &UTC })
            .map(Some)
            .ok_or_else(|| format!("a torrent's time {text:?} is not a date")),
        other => Err(format!("a torrent's time {} is not a date", other.shown())),
    }
}

/// `FreeTorrent` as .NET's `Enum.TryParse` reads it, without case: a number (even one no value
/// has), names joined by commas (their values or-ed, observed `free-names`), spaces around;
/// anything else is `Normal` (0).
fn free_kind(v: Option<&str>) -> i64 {
    let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) else { return 0 };
    if v.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+') {
        return parse_int64(v).unwrap_or(0);
    }
    let mut out = 0;
    for name in v.split(',') {
        out |= match name.trim().to_ascii_lowercase().as_str() {
            "normal" => 0,
            "freeleech" => 1,
            "neutral" => 2,
            "either" => 3,
            _ => return 0,
        };
    }
    out
}

/// A torrent's date key, release and peers; none when it is dropped (not a `Torrent`, not free
/// with freeleech only, no category or not a requested one).
#[allow(clippy::too_many_arguments, reason = "the group's fields, the search's and the torrent each read apart")]
fn row(
    t: &GazelleGames,
    group: i32,
    platforms: &[Option<String>],
    year: Option<i32>,
    key: &str,
    torrent: Item<Torrent>,
    categories: &mut Vec<u32>,
    passkey: &str,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    let id = parse_int32(key).ok_or_else(|| row(format!("a torrent's id {key:?} is not a number")))?;
    let r = match torrent {
        Item::Is(r) => r,
        _ => return Err(row(format!("torrent {id} is not an object"))),
    };
    let text = |v: Newton, f: &str| v.text(f).map_err(row);
    let category = int32(r.category, "CategoryId").map_err(row)?;
    let format = text(r.format, "Format")?;
    let encoding = text(r.encoding, "Encoding")?;
    let language = text(r.language, "Language")?;
    let region = text(r.region, "Region")?;
    let remaster_year = text(r.remaster_year, "RemasterYear")?;
    let remaster_title = text(r.remaster_title, "RemasterTitle")?;
    let release_title = text(r.release_title, "ReleaseTitle")?;
    let misc = text(r.misc, "Miscellaneous")?;
    let scene = int32(r.scene, "Scene").map_err(row)?;
    let dupable = int32(r.dupable, "Dupable").map_err(row)?;
    let time = utc_time(&r.time).map_err(row)?;
    let kind = text(r.kind, "TorrentType")?;
    let files = int32(r.files, "FileCount").map_err(row)?;
    let size = text(r.size, "Size")?;
    let snatched = int32_or_none(r.snatched, "Snatched").map_err(row)?;
    let seeders = int32(r.seeders, "Seeders").map_err(row)?;
    let leechers = int32(r.leechers, "Leechers").map_err(row)?;
    let free = text(r.free, "FreeTorrent")?;
    r.personal.boolean("PersonalFL").map_err(row)?;
    let low_seed = r.low_seed.boolean("LowSeedFL").map_err(row)?;
    let dox = text(r.dox, "GameDOXType")?;
    // `long.Parse` (observed `size-*`: a number's text read, null and fractions fail).
    let size = size
        .as_deref()
        .and_then(parse_int64)
        .ok_or_else(|| row(format!("torrent {id}'s size {size:?} is not a whole number")))?;
    // A torrent without a type fails (Prowlarr's `ToUpper`, `type-null`); a link is no file.
    let kind = kind.ok_or_else(|| row(format!("torrent {id} has no `TorrentType`")))?;
    if !kind.eq_ignore_ascii_case("torrent") {
        return Ok(None);
    }
    if categories.is_empty() {
        t.caps.map.add_release_categories(&category.to_string(), categories, 0);
    }
    let kind = free_kind(free.as_deref());
    let download_free = kind == 1 || kind == 2 || low_seed;
    if t.freeleech && !download_free {
        return Ok(None);
    }
    if categories.is_empty() || !wanted(categories, requested) {
        return Ok(None);
    }
    let blank = |s: &Option<String>| s.as_deref().is_none_or(|s| s.trim().is_empty());
    let mut title = dredgr_engine::filter::html_decode(release_title.as_deref().unwrap_or(""));
    if let Some(y) = year.filter(|&y| y > 0)
        && !title.trim().is_empty()
        && !has_year(&title)
    {
        title.push_str(&format!(" ({y})"));
    }
    if !blank(&remaster_title) {
        let remaster = format!(
            "{} {}",
            dredgr_engine::filter::html_decode(remaster_title.as_deref().unwrap_or("")),
            remaster_year.as_deref().unwrap_or("")
        );
        title.push_str(&format!(" [{}]", remaster.trim()));
    }
    let mut flags: Vec<String> =
        vec![format!("{} {}", format.as_deref().unwrap_or(""), encoding.as_deref().unwrap_or("")).trim().to_string()];
    if !platforms.is_empty() {
        flags.push(platforms.iter().map(|p| p.as_deref().unwrap_or("")).collect::<Vec<_>>().join(", "));
    }
    flags.extend([language, region, misc].into_iter().map(Option::unwrap_or_default));
    if dupable == 1 {
        flags.push("Trumpable".into());
    }
    flags.retain(|f| !f.trim().is_empty());
    if !flags.is_empty() {
        title.push_str(&format!(" [{}]", flags.join(" / ")));
    }
    if let Some(d) = dox.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        title.push_str(&format!(" [{d}]"));
    }
    let details = format!("{}torrents.php?id={group}&torrentid={id}", t.base);
    let mut download = format!("{}torrents.php?action=download&id={id}&authkey=prowlarr&torrent_pass=", t.base);
    dredgr_engine::filter::push_url_encoded(passkey, &mut download);
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories: categories.clone(),
        size: Some(size.max(0)),
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: snatched.map(|g| u64::try_from(g).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published: time.unwrap_or(clock.now),
        download_volume_factor: Some(if download_free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if kind == 2 { 0.0 } else { 1.0 }),
        minimum_seed_time: Some(SEED_TIME),
        tags: if scene == 1 { tags::SCENE } else { 0 },
        ..Release::default()
    };
    let peers = u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0);
    Ok(Some((time.map_or(i64::MIN, |t| t.0), release, peers)))
}

/// Whether the title names a year (Prowlarr's `\b(?:19|20|21)\d{2}\b`, observed `rows` 1007,
/// `title-year`).
fn has_year(title: &str) -> bool {
    static YEAR: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let re = YEAR.get_or_init(|| {
        dredgr_engine::regex::Regex::new(r"\b(?:19|20|21)\d{2}\b").expect("the year's pattern compiles")
    });
    re.is_match(title).unwrap_or(false)
}

/// An object of entries by key, null (or missing), or anything else (a list, as the site
/// writes an empty one, a text).
#[derive(Default)]
enum Dict<T> {
    Entries(Vec<(String, Item<T>)>),
    #[default]
    Null,
    Other,
}

impl<'de, T: Fields> serde::Deserialize<'de> for Dict<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Fields> Visitor<'de> for V<T> {
            type Value = Dict<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_unit<E>(self) -> Result<Dict<T>, E> {
                Ok(Dict::Null)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Dict<T>, A::Error> {
                let mut out: Vec<(String, Item<T>)> = Vec::new();
                while let Some(k) = a.next_key::<String>()? {
                    let v: Item<T> = a.next_value()?;
                    // A repeated key: the last value, in the first's place (as `JObject`).
                    match out.iter_mut().find(|(o, _)| *o == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Dict::Entries(out))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Dict<T>, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Dict::Other)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Dict<T>, E> {
                Ok(Dict::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Dict<T>, E> {
                Ok(Dict::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Dict<T>, E> {
                Ok(Dict::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Dict<T>, E> {
                Ok(Dict::Other)
            }
            fn visit_str<E>(self, _: &str) -> Result<Dict<T>, E> {
                Ok(Dict::Other)
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// Fields read by their keys without case; others skipped.
macro_rules! fields {
    ($t:ty { $($k:literal => $f:ident),* $(,)? }) => {
        impl Fields for $t {
            fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
                match k {
                    $($k => self.$f = a.next_value()?,)*
                    _ => {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(())
            }
        }
    };
}

/// The answer as Prowlarr's `GazelleGamesResponse` holds it.
#[derive(Default)]
struct Answer {
    status: Newton,
    response: Dict<Group>,
}
fields!(Answer { "status" => status, "response" => response });

#[derive(Default)]
struct Group {
    artists: ListOf<Artist>,
    torrents: Dict<Torrent>,
    year: Newton,
}
fields!(Group { "artists" => artists, "torrents" => torrents, "year" => year });

#[derive(Default)]
struct Artist {
    id: Newton,
    name: Newton,
}
fields!(Artist { "id" => id, "name" => name });

/// A torrent as Prowlarr's `GazelleGamesTorrent` holds it.
#[derive(Default)]
struct Torrent {
    category: Newton,
    format: Newton,
    encoding: Newton,
    language: Newton,
    region: Newton,
    remaster_year: Newton,
    remaster_title: Newton,
    release_title: Newton,
    misc: Newton,
    scene: Newton,
    dupable: Newton,
    time: Newton,
    kind: Newton,
    files: Newton,
    size: Newton,
    snatched: Newton,
    seeders: Newton,
    leechers: Newton,
    free: Newton,
    personal: Newton,
    low_seed: Newton,
    dox: Newton,
}
fields!(Torrent {
    "categoryid" => category, "format" => format, "encoding" => encoding, "language" => language, "region" => region,
    "remasteryear" => remaster_year, "remastertitle" => remaster_title, "releasetitle" => release_title, "miscellaneous" => misc,
    "scene" => scene, "dupable" => dupable, "time" => time, "torrenttype" => kind, "filecount" => files, "size" => size,
    "snatched" => snatched, "seeders" => seeders, "leechers" => leechers, "freetorrent" => free, "personalfl" => personal,
    "lowseedfl" => low_seed, "gamedoxtype" => dox,
});

/// The user's data as Prowlarr's `GazelleGamesUserResponse` holds it.
#[derive(Default)]
struct UserAnswer {
    status: Newton,
    response: Item<User>,
}
fields!(UserAnswer { "status" => status, "response" => response });

#[derive(Default)]
struct User {
    passkey: Newton,
}
fields!(User { "passkey" => passkey });

/// The stored setting Prowlarr keeps the add's passkey in (observed `rows` `stored`).
pub(crate) const STORED_PASSKEY: &str = "passkey";

/// dredgr's session holding Prowlarr's kept passkey: `None` when it is blank.
pub(crate) fn session_of(passkey: &str) -> Option<Vec<(String, String)>> {
    let p = passkey.trim();
    (!p.is_empty()).then(|| vec![(PASSKEY_KEPT_AS.to_string(), p.to_string())])
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::search::SearchType;

    use super::*;

    static ZONE: FixedZone = FixedZone(0);
    const BASE: &str = "https://gazellegames.net/";

    fn ggn(settings: &[(&'static str, &'static str)]) -> GazelleGames {
        let settings = settings.to_vec();
        GazelleGames::new(BASE.into(), move |k| settings.iter().find(|(n, _)| *n == k).map_or("", |(_, v)| *v))
            .expect("made")
    }

    fn native(key: &str) -> crate::Native {
        crate::Native::new("gazellegames", BASE, &[("apikey".into(), key.into())]).expect("made")
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &ZONE }
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn user(passkey: &str) -> Response {
        json(&format!(r#"{{"status":"success","response":{{"passkey":"{passkey}"}}}}"#))
    }

    const SEARCH: &str = "https://gazellegames.net/api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time&order_way=desc";

    /// The searches as Prowlarr sends them (observed `modes-*`, `cats-*`, `sizes`, `paging`,
    /// `group-names`, `freeleech`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = ggn(&[("apikey", " k-1 ")]);
        let q = |kind, text: &str| Query { kind, q: Some(text.into()), ..Query::default() };
        assert_eq!(t.search_url(&Query::default()).as_deref(), Some(SEARCH));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "Some.Game.2010")),
            Some(format!("{SEARCH}&searchstr=Some+Game+2010"))
        );
        assert_eq!(t.search_url(&q(SearchType::Tv, "  Some Show ")), Some(format!("{SEARCH}&searchstr=Some+Show")));
        assert_eq!(
            t.search_url(&Query { categories: vec![4050], ..Query::default() }),
            Some(format!("{SEARCH}&artistcheck[]=DOS&artistcheck[]=Windows"))
        );
        assert_eq!(t.search_url(&Query { categories: vec![7000], ..Query::default() }).as_deref(), Some(SEARCH));
        assert_eq!(t.search_url(&Query { categories: vec![2000], ..Query::default() }), None);
        assert_eq!(t.search_url(&Query { offset: Some(100), ..Query::default() }), None);
        assert_eq!(
            t.search_url(&Query { kind: SearchType::Movie, imdbid: Some("tt0111161".into()), ..Query::default() }),
            None
        );
        assert_eq!(
            t.search_url(&Query { minsize: Some(5 << 20), maxsize: Some(1000), ..Query::default() }),
            Some(format!("{SEARCH}&sizesmall=5"))
        );
        let t = ggn(&[("apikey", "k"), ("searchGroupNames", "true"), ("freeleechOnly", "true")]);
        assert_eq!(
            t.search_url(&q(SearchType::Search, "Some.Game")),
            Some(format!("{SEARCH}&groupname=Some+Game&freetorrent=1"))
        );
        assert!(GazelleGames::new(BASE.into(), |_| "kéy").is_err());
    }

    /// The Switch 2, a platform the site added after Prowlarr 2.7.0.5723 (EXPLAINED
    /// `gazellegames-switch-2`): a console search asks it beside the Switch, and its groups'
    /// releases are Console/Other from the platform.
    #[test]
    fn switch_2_is_a_console() {
        let t = ggn(&[("apikey", "k")]);
        let asked = t.search_url(&Query { categories: vec![1000], ..Query::default() }).expect("a console search");
        assert!(asked.contains("&artistcheck[]=Switch&artistcheck[]=Switch+2&artistcheck[]=Virtual+Boy&"), "{asked}");
        let mut categories = Vec::new();
        t.caps.map.add_desc_categories("Switch 2", &mut categories, 0);
        assert!(categories.contains(&1090), "{categories:?}");
    }

    /// The test's passkey first, then the search; the key trimmed in `X-API-Key`, files
    /// without it.
    #[test]
    fn the_passkey_is_asked_and_kept() {
        let t = native(" k-1 ");
        let mut session = Session::new();
        let q = Query::default();
        let mut asked = Vec::new();
        let body = r#"{"status":"success","response":{"101":{"Year":2010,"Artists":[{"id":"1","name":"Windows"}],"Torrents":{"1001":{"ReleaseTitle":"Some.Game","Time":"2026-11-10 12:34:56","TorrentType":"Torrent","Size":"100","Seeders":2,"Leechers":1}}}}}"#;
        let out = crate::run_blocking(t.search(&mut session, &q, clock()), |req| {
            asked.push((req.url.clone(), req.headers.clone()));
            if req.url.ends_with("quick_user") { user(" p-1 ") } else { json(body) }
        })
        .expect("read");
        assert_eq!(asked.len(), 2);
        assert!(
            asked[0].0.ends_with("api.php?request=quick_user")
                && asked[0].1.contains(&("X-API-Key".into(), "k-1".into())),
            "{asked:?}"
        );
        assert_eq!(kept_passkey(&session), Some("p-1"));
        let r = out.releases.get(0).expect("a release").to_owned();
        assert_eq!(
            r.download.as_deref(),
            Some("https://gazellegames.net/torrents.php?action=download&id=1001&authkey=prowlarr&torrent_pass=p-1")
        );
        assert_eq!(r.title, "Some.Game (2010) [Windows]");
        // Kept: the next search asks no passkey; the test asks again.
        let mut n = 0;
        crate::run_blocking(t.search(&mut session, &q, clock()), |_| {
            n += 1;
            json(body)
        })
        .expect("read");
        assert_eq!(n, 1);
        forget_passkey(&mut session);
        assert_eq!(kept_passkey(&session), None);
        // A user's data without a passkey fails the search as Prowlarr words it.
        let err = crate::run_blocking(t.search(&mut session, &q, clock()), |_| {
            json(r#"{"status":"Success","response":{"passkey":"p"}}"#)
        })
        .expect_err("refused");
        assert_eq!(err, SearchError::Login(LoginError::Rejected(NO_PASSKEY.into())));
        // A link written without a passkey asks for it, then the file without the key.
        let mut asked = Vec::new();
        let link = "https://gazellegames.net/torrents.php?action=download&id=1001&authkey=prowlarr&torrent_pass=";
        crate::run_blocking(t.grab(&mut session, link).expect("a grab"), |req| {
            asked.push((req.url.clone(), req.headers.len()));
            if req.url.ends_with("quick_user") {
                user("p 2")
            } else {
                Response { status: 200, headers: Vec::new(), body: b"d4:infod4:name1:xee".to_vec() }
            }
        })
        .expect("grabbed");
        assert_eq!(asked[1], (format!("{link}p+2"), 0));
    }

    /// Rows as Prowlarr reads them (observed `rows`): the title's year, remaster, flags and
    /// DOX type, the platforms' categories or the first torrent's own for the whole group,
    /// links, factors; not a `Torrent` left out; newest first.
    #[test]
    fn rows_are_read_as_observed() {
        let t = native("k");
        let tor = |id: u32, extra: &str| {
            format!(
                r#""{id}":{{"ReleaseTitle":"Game {id}","Time":"2026-11-{:02} 10:00:00","TorrentType":"Torrent","Size":"100","Seeders":2,"Leechers":1,"Language":"English"{extra}}}"#,
                id % 28 + 1
            )
        };
        let body = format!(
            r#"{{"status":"success","response":{{"1":{{"Year":2010,"Artists":[{{"name":"windows"}},{{"name":"Linux"}}],"Torrents":{{{},{},{}}}}},"2":{{"Year":0,"Artists":[],"Torrents":{{{},{}}}}},"3":{{"Artists":[],"Torrents":[]}}}}}}"#,
            tor(
                10,
                r#","RemasterTitle":"GOTY &amp; Ed","RemasterYear":"2012","Format":"Archive","Dupable":1,"GameDOXType":" Update ","FreeTorrent":"Normal, Neutral""#
            ),
            tor(11, r#","TorrentType":"Link""#),
            tor(12, r#","ReleaseTitle":"Game 1999","Scene":"1","LowSeedFL":1"#),
            tor(5, r#","CategoryID":2"#),
            tor(4, r#","CategoryID":3,"FreeTorrent":" 1 ""#),
        );
        let mut session = Session::from_cookies(vec![(PASSKEY_KEPT_AS.into(), "p".into())]);
        let q = Query::default();
        let out = crate::run_blocking(t.search(&mut session, &q, clock()), |_| json(&body)).expect("read");
        let rows: Vec<Release> = out.releases.iter().map(|r| r.to_owned()).collect();
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Game 1999 [windows, Linux / English]",
                "Game 10 (2010) [GOTY & Ed 2012] [Archive / windows, Linux / English / Trumpable] [Update]",
                "Game 5 [English]",
                "Game 4 [English]"
            ]
        );
        assert_eq!(rows[0].categories, [4050, custom_id("Windows"), 1090, custom_id("Linux")]);
        assert_eq!(
            (rows[0].download_volume_factor, rows[0].upload_volume_factor, rows[0].tags),
            (Some(0.0), Some(1.0), tags::SCENE)
        );
        assert_eq!((rows[1].download_volume_factor, rows[1].upload_volume_factor), (Some(0.0), Some(0.0)));
        // The first torrent's category for the group's others too.
        assert_eq!(
            (rows[2].categories.as_slice(), rows[3].categories.as_slice()),
            ([4010, 100_002].as_slice(), [4010, 100_002].as_slice())
        );
        assert_eq!(rows[3].download_volume_factor, Some(0.0));
        assert_eq!(rows[1].details.as_deref(), Some("https://gazellegames.net/torrents.php?id=1&torrentid=10"));
        assert_eq!((rows[1].minimum_seed_time, rows[1].size), (Some(SEED_TIME), Some(100)));
    }

    /// `FreeTorrent` as `Enum.TryParse` (observed `free-*`).
    #[test]
    fn free_kinds_are_dotnets() {
        for (v, want) in [
            (None, 0),
            (Some(""), 0),
            (Some("1"), 1),
            (Some(" 2 "), 2),
            (Some("neutral"), 2),
            (Some("FreeLeech"), 1),
            (Some("Normal, Neutral"), 2),
            (Some("5"), 5),
            (Some("Free"), 0),
        ] {
            assert_eq!(free_kind(v), want, "{v:?}");
        }
    }

    /// An import takes Prowlarr's stored passkey into the session.
    #[test]
    fn the_stored_passkey_is_the_session() {
        let (name, session) =
            crate::stored_session("GazelleGames", &serde_json::json!({"passkey": " p-9 "})).expect("kept");
        assert_eq!((name, session), ("passkey", Some(vec![(PASSKEY_KEPT_AS.to_string(), "p-9".to_string())])));
        assert_eq!(crate::stored_session("GazelleGames", &serde_json::json!({"passkey": ""})).expect("kept").1, None);
    }
}
