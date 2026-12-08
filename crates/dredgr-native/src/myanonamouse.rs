//! MyAnonamouse, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/MyAnonamouse.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/myanonamouse.json` and `myanonamouse-clock.json` (`cargo xt compare native
//! myanonamouse`), replayed by `compare_native::replay`.
//!
//! - No login: every request carries the `mam_id` cookie: the one the site last set (kept in the
//!   indexer's session, as Prowlarr keeps it), else the user's setting.
//! - Search: `GET <base>tor/js/loadSearchJSONbasic.php?tor[text]=..&tor[searchType]=..&..`, the
//!   term's runs of non-word characters one space; the site's categories as `tor[cat][<i>]`, or
//!   `tor[cat][]=0` for all; the app's offset and limit; sizes.
//! - Answer: `{"data": [..]}` read as Newtonsoft reads it into Prowlarr's class (the conversions
//!   below); `Nothing returned, out of ..` is no torrents. The user's class (`jsonLoad.php`,
//!   asked after an answer once an hour) says whether a torrent free to VIPs is free.
//! - Files at `tor/download.php?tid=<id>`, `&fl=1` to spend a freeleech wedge when the setting
//!   asks and the torrent is not free; fetched with the cookie.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::iptorrents::{GrabRun, MAX_REDIRECTS};
use crate::{Rows, Setting, SettingKind, Spec, term};

const TYPES: &[(&str, &str)] = &[
    ("0", "All torrents"),
    ("1", "Only active"),
    ("2", "Freeleech"),
    ("3", "Freeleech or VIP"),
    ("4", "VIP"),
    ("5", "Not VIP"),
];

const LANGUAGES: &[(&str, &str)] = &[
    ("1", "English"),
    ("17", "Afrikaans"),
    ("32", "Arabic"),
    ("35", "Bengali"),
    ("51", "Bosnian"),
    ("18", "Bulgarian"),
    ("6", "Burmese"),
    ("44", "Cantonese"),
    ("19", "Catalan"),
    ("2", "Chinese"),
    ("49", "Croatian"),
    ("20", "Czech"),
    ("21", "Danish"),
    ("22", "Dutch"),
    ("61", "Estonian"),
    ("39", "Farsi"),
    ("23", "Finnish"),
    ("36", "French"),
    ("37", "German"),
    ("26", "Greek"),
    ("59", "Greek, Ancient"),
    ("3", "Gujarati"),
    ("27", "Hebrew"),
    ("8", "Hindi"),
    ("28", "Hungarian"),
    ("63", "Icelandic"),
    ("53", "Indonesian"),
    ("56", "Irish"),
    ("43", "Italian"),
    ("38", "Japanese"),
    ("12", "Javanese"),
    ("5", "Kannada"),
    ("41", "Korean"),
    ("50", "Lithuanian"),
    ("46", "Latin"),
    ("62", "Latvian"),
    ("33", "Malay"),
    ("58", "Malayalam"),
    ("57", "Manx"),
    ("9", "Marathi"),
    ("48", "Norwegian"),
    ("45", "Polish"),
    ("34", "Portuguese"),
    ("52", "Brazilian Portuguese (BP)"),
    ("14", "Punjabi"),
    ("30", "Romanian"),
    ("16", "Russian"),
    ("24", "Scottish Gaelic"),
    ("60", "Sanskrit"),
    ("31", "Serbian"),
    ("54", "Slovenian"),
    ("4", "Spanish"),
    ("55", "Castilian Spanish"),
    ("40", "Swedish"),
    ("29", "Tagalog"),
    ("11", "Tamil"),
    ("10", "Telugu"),
    ("7", "Thai"),
    ("42", "Turkish"),
    ("25", "Ukrainian"),
    ("15", "Urdu"),
    ("13", "Vietnamese"),
    ("47", "Other"),
];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "mamId",
        label: "Mam Id",
        kind: SettingKind::Text,
        help: "Mam Session Id (Created Under Preferences -> Security)",
        required: true,
        default: "",
    },
    Setting {
        name: "searchType",
        label: "Search Type",
        kind: SettingKind::Select(TYPES),
        help: "Specify the desired search type",
        required: false,
        default: "0",
    },
    Setting {
        name: "searchInDescription",
        label: "Search in description",
        kind: SettingKind::Checkbox,
        help: "Search text in the description",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchInSeries",
        label: "Search in series",
        kind: SettingKind::Checkbox,
        help: "Search text in the series",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchInFilenames",
        label: "Search in filenames",
        kind: SettingKind::Checkbox,
        help: "Search text in the filenames",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchLanguages",
        label: "Search Languages",
        kind: SettingKind::MultiSelect(LANGUAGES),
        help: "Specify the desired languages. If unspecified, all available languages will be searched",
        required: false,
        default: "",
    },
    Setting {
        name: "useFreeleechWedge",
        label: "Use Freeleech Wedges",
        kind: SettingKind::Checkbox,
        help: "Use freeleech wedges on the files of torrents not free",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "myanonamouse",
    name: "MyAnonamouse",
    implementation: "MyAnonamouse",
    description: "MyAnonaMouse (MAM) is a large ebook and audiobook tracker.",
    language: "en-US",
    links: &["https://www.myanonamouse.net/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "native-select-options",
        "rows-left-out",
        "myanonamouse-out-of-range",
        "myanonamouse-class",
        "myanonamouse-author-info",
        "myanonamouse-cookie-setting",
        "myanonamouse-json-type",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's for MyAnonamouse.
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// How long the user's class is kept (Prowlarr's hour, observed `c-429`).
const CLASS_KEPT: i64 = 3600;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("13", 3030, "AudioBooks"),
    ("14", 7020, "E-Books"),
    ("15", 3030, "Musicology"),
    ("16", 3030, "Radio"),
    ("39", 3030, "Audiobooks - Action/Adventure"),
    ("49", 3030, "Audiobooks - Art"),
    ("50", 3030, "Audiobooks - Biographical"),
    ("83", 3030, "Audiobooks - Business"),
    ("51", 3030, "Audiobooks - Computer/Internet"),
    ("97", 3030, "Audiobooks - Crafts"),
    ("40", 3030, "Audiobooks - Crime/Thriller"),
    ("41", 3030, "Audiobooks - Fantasy"),
    ("106", 3030, "Audiobooks - Food"),
    ("42", 3030, "Audiobooks - General Fiction"),
    ("52", 3030, "Audiobooks - General Non-Fic"),
    ("98", 3030, "Audiobooks - Historical Fiction"),
    ("54", 3030, "Audiobooks - History"),
    ("55", 3030, "Audiobooks - Home/Garden"),
    ("43", 3030, "Audiobooks - Horror"),
    ("99", 3030, "Audiobooks - Humor"),
    ("84", 3030, "Audiobooks - Instructional"),
    ("44", 3030, "Audiobooks - Juvenile"),
    ("56", 3030, "Audiobooks - Language"),
    ("45", 3030, "Audiobooks - Literary Classics"),
    ("57", 3030, "Audiobooks - Math/Science/Tech"),
    ("85", 3030, "Audiobooks - Medical"),
    ("87", 3030, "Audiobooks - Mystery"),
    ("119", 3030, "Audiobooks - Nature"),
    ("88", 3030, "Audiobooks - Philosophy"),
    ("58", 3030, "Audiobooks - Pol/Soc/Relig"),
    ("59", 3030, "Audiobooks - Recreation"),
    ("46", 3030, "Audiobooks - Romance"),
    ("47", 3030, "Audiobooks - Science Fiction"),
    ("53", 3030, "Audiobooks - Self-Help"),
    ("89", 3030, "Audiobooks - Travel/Adventure"),
    ("100", 3030, "Audiobooks - True Crime"),
    ("108", 3030, "Audiobooks - Urban Fantasy"),
    ("48", 3030, "Audiobooks - Western"),
    ("111", 3030, "Audiobooks - Young Adult"),
    ("60", 7020, "Ebooks - Action/Adventure"),
    ("71", 7020, "Ebooks - Art"),
    ("72", 7020, "Ebooks - Biographical"),
    ("90", 7020, "Ebooks - Business"),
    ("61", 7030, "Ebooks - Comics/Graphic novels"),
    ("73", 7020, "Ebooks - Computer/Internet"),
    ("101", 7020, "Ebooks - Crafts"),
    ("62", 7020, "Ebooks - Crime/Thriller"),
    ("63", 7020, "Ebooks - Fantasy"),
    ("107", 7020, "Ebooks - Food"),
    ("64", 7020, "Ebooks - General Fiction"),
    ("74", 7020, "Ebooks - General Non-Fiction"),
    ("102", 7020, "Ebooks - Historical Fiction"),
    ("76", 7020, "Ebooks - History"),
    ("77", 7020, "Ebooks - Home/Garden"),
    ("65", 7020, "Ebooks - Horror"),
    ("103", 7020, "Ebooks - Humor"),
    ("115", 7020, "Ebooks - Illusion/Magic"),
    ("91", 7020, "Ebooks - Instructional"),
    ("66", 7020, "Ebooks - Juvenile"),
    ("78", 7020, "Ebooks - Language"),
    ("67", 7020, "Ebooks - Literary Classics"),
    ("79", 7010, "Ebooks - Magazines/Newspapers"),
    ("80", 7040, "Ebooks - Math/Science/Tech"),
    ("92", 7020, "Ebooks - Medical"),
    ("118", 7020, "Ebooks - Mixed Collections"),
    ("94", 7020, "Ebooks - Mystery"),
    ("120", 7020, "Ebooks - Nature"),
    ("95", 7020, "Ebooks - Philosophy"),
    ("81", 7020, "Ebooks - Pol/Soc/Relig"),
    ("82", 7020, "Ebooks - Recreation"),
    ("68", 7020, "Ebooks - Romance"),
    ("69", 7020, "Ebooks - Science Fiction"),
    ("75", 7020, "Ebooks - Self-Help"),
    ("96", 7020, "Ebooks - Travel/Adventure"),
    ("104", 7020, "Ebooks - True Crime"),
    ("109", 7020, "Ebooks - Urban Fantasy"),
    ("70", 7020, "Ebooks - Western"),
    ("112", 7020, "Ebooks - Young Adult"),
    ("19", 3030, "Guitar/Bass Tabs"),
    ("20", 3030, "Individual Sheet"),
    ("24", 3030, "Individual Sheet MP3"),
    ("126", 3030, "Instructional Book with Video"),
    ("22", 3030, "Instructional Media - Music"),
    ("113", 3030, "Lick Library - LTP/Jam With"),
    ("114", 3030, "Lick Library - Techniques/QL"),
    ("17", 3030, "Music - Complete Editions"),
    ("26", 3030, "Music Book"),
    ("27", 3030, "Music Book MP3"),
    ("30", 3030, "Sheet Collection"),
    ("31", 3030, "Sheet Collection MP3"),
    ("127", 3030, "Radio -  Comedy"),
    ("130", 3030, "Radio - Drama"),
    ("128", 3030, "Radio - Factual/Documentary"),
    ("132", 3030, "Radio - Reading"),
];

/// The torrent's minimum ratio and seed time Prowlarr states (72 hours).
const SEED_TIME: u64 = 259_200;

/// The user classes to whom a VIP freeleech is free (Prowlarr's, observed `class-*`).
const VIP_CLASSES: &[&str] = &["VIP", "Elite VIP"];

#[derive(Debug)]
pub struct MyAnonamouse {
    pub(crate) base: String,
    mam_id: String,
    search_type: &'static str,
    in_description: bool,
    in_series: bool,
    in_filenames: bool,
    languages: Vec<String>,
    wedge: bool,
    pub(crate) caps: Caps,
}

/// Where the session keeps the user's class as last asked (`<1 or 0>:<unix seconds>`: whether a
/// VIP freeleech is free to them, and when asked): never sent, it goes with the session from
/// the add's test to the saved indexer as Prowlarr's cache does (observed `modes-*`: the first
/// search after the add asks no class), and is dropped with the cookies.
pub(crate) const CLASS_KEPT_AS: &str = "dredgr:mam-class";

impl MyAnonamouse {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> MyAnonamouse {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.to_string()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let search_type = match get("searchType").trim() {
            "1" => "active",
            "2" => "fl",
            "3" => "fl-VIP",
            "4" => "VIP",
            "5" => "nVIP",
            _ => "all",
        };
        let languages =
            get("searchLanguages").split(',').map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        MyAnonamouse {
            base,
            mam_id: cookie_value(get("mamId")).to_string(),
            search_type,
            in_description: get("searchInDescription") == "true",
            in_series: get("searchInSeries") == "true",
            in_filenames: get("searchInFilenames") == "true",
            languages,
            wedge: get("useFreeleechWedge") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.mam_id.as_str()]
    }

    /// The search's address, or none when the site is not asked (a parameter or category the
    /// caps lack, `book-author`, `unmapped`; a term of no word, `q-symbols`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        // Searches and book searches only (`modes-c`: films, shows and music ask nothing).
        if !matches!(q.kind, SearchType::Search | SearchType::Book) || self.caps.answers_empty(q) {
            return None;
        }
        // Prowlarr's term rules, then every run of non-word characters one space, trimmed
        // (`q-special`: `Ender s Game ..`, `q-accent`: `2²` is `2`).
        let given = q.q.as_deref().unwrap_or("");
        let text = term::non_words(&term::sanitized(given));
        if !given.trim().is_empty() && text.is_empty() {
            return None;
        }
        let mut url = format!("{}tor/js/loadSearchJSONbasic.php?tor[text]=", self.base);
        dredgr_engine::filter::push_url_encoded(&text, &mut url);
        url.push_str("&tor[searchType]=");
        url.push_str(self.search_type);
        url.push_str("&tor[srchIn][title]=true&tor[srchIn][author]=true&tor[srchIn][narrator]=true&tor[searchIn]=torrents&tor[sortType]=default");
        url.push_str(&format!(
            "&tor[startNumber]={}&perpage={}&thumbnails=1&description=1",
            q.offset.unwrap_or(0),
            q.limit.unwrap_or(PAGE)
        ));
        for (on, field) in
            [(self.in_description, "description"), (self.in_series, "series"), (self.in_filenames, "filenames")]
        {
            if on {
                url.push_str(&format!("&tor[srchIn][{field}]=true"));
            }
        }
        for (i, l) in self.languages.iter().enumerate() {
            url.push_str(&format!("&tor[browse_lang][{i}]="));
            dredgr_engine::filter::push_url_encoded(l, &mut url);
        }
        // The site's categories in the caps' order (`cats-*`), all of them as `[]=0`.
        let cats = self.caps.map.tracker_categories(&q.categories);
        if cats.is_empty() {
            url.push_str("&tor[cat][]=0");
        }
        for (i, c) in cats.iter().enumerate() {
            url.push_str(&format!("&tor[cat][{i}]={c}"));
        }
        // Sizes in bytes (`size-range`).
        let (min, max) = (q.minsize.filter(|&s| s > 0), q.maxsize.filter(|&s| s > 0));
        if let Some(s) = min {
            url.push_str(&format!("&tor[minSize]={s}"));
        }
        if let Some(s) = max {
            url.push_str(&format!("&tor[maxSize]={s}"));
        }
        if min.is_some() || max.is_some() {
            url.push_str("&tor[unit]=1");
        }
        Some(url)
    }

    /// The `Cookie` header: the `mam_id` the site last set, else the setting (`cookie-rotated`).
    fn cookie(&self, session: &Session) -> String {
        let kept = session.cookies().iter().find(|(n, v)| n == "mam_id" && !v.trim().is_empty());
        format!("mam_id={}", kept.map_or(self.mam_id.as_str(), |(_, v)| v.as_str()))
    }

    /// The user's class as the session keeps it, while it is less than an hour old.
    fn class_at(session: &Session, now: Timestamp) -> Option<bool> {
        let (_, v) = session.cookies().iter().find(|(n, _)| n == CLASS_KEPT_AS)?;
        let (vip, at) = v.split_once(':')?;
        let at: i64 = at.parse().ok()?;
        (now.0 < at + CLASS_KEPT).then_some(vip == "1")
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            session,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            asked_401: false,
            rows: None,
            result: None,
            categories: query.categories.clone(),
            now: clock.now,
        }
    }

    /// A torrent's file, fetched with the cookie (observed `rows`, `cookie-rotated`).
    pub(crate) fn grab<'a>(&self, session: &Session, link: &str) -> GrabRun<'a> {
        GrabRun::with_owned_header(self.cookie(session), link)
    }
}

/// The `mam_id` of the setting: trimmed, and without a `mam_id=` the user pasted with it
/// (EXPLAINED `myanonamouse-cookie-setting`; Prowlarr sends them as written, `cookie-spaces`,
/// `cookie-named`, and the site refuses them).
fn cookie_value(setting: &str) -> &str {
    let v = setting.trim();
    v.strip_prefix("mam_id=").map_or(v, str::trim)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    AskClass,
    WaitClass,
    Done,
}

/// A MyAnonamouse search in progress: the search, its redirects followed with the cookie
/// (`redirect-page`; a stale cookie's `login.php` is then not JSON, `redirect-login`); asked
/// again once on a 401 (`e401`); a 5xx asked three times by the transport (`e500`). Then the
/// user's class when none is kept.
pub struct SearchRun<'a> {
    t: &'a MyAnonamouse,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    hops: u32,
    asked_401: bool,
    /// The answer's torrents, read, waiting for the user's class.
    rows: Option<Vec<Torrent>>,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    now: Timestamp,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers =
                    vec![("Accept".into(), "application/json".into()), ("Cookie".into(), self.t.cookie(self.session))];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::AskClass => {
                self.state = State::WaitClass;
                let headers =
                    vec![("Accept".into(), "application/json".into()), ("Cookie".into(), self.t.cookie(self.session))];
                Step::Request(Request {
                    method: Method::Get,
                    url: format!("{}/jsonLoad.php", self.t.base.trim_end_matches('/')),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait | State::WaitClass => panic!("MyAnonamouse: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::Wait => self.feed_search(resp),
            State::WaitClass => self.feed_class(resp),
            _ => panic!("MyAnonamouse: an answer nobody asked for"),
        }
    }

    fn feed_search(&mut self, resp: Response) {
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = Some(dredgr_engine::release::resolve_url(self.url.as_deref().unwrap_or(""), location));
            self.state = State::Ask;
            return;
        }
        let answer = match resp.status {
            401 if !self.asked_401 => {
                self.asked_401 = true;
                self.state = State::Ask;
                return;
            }
            // A stale `mam_id` (Prowlarr's words; the cookie kept, `e403`).
            403 => Err(SearchError::Response("[403 Forbidden] - mam_id expired or invalid".into())),
            200 => read(&resp),
            s => Err(SearchError::Status(s)),
        };
        match answer {
            Ok(rows) => {
                // The `mam_id` the site set kept; the one sent when it set none (`cookie-none`).
                let sent = self.t.cookie(self.session);
                self.session.absorb(&resp.headers);
                if !self.session.cookies().iter().any(|(n, v)| n == "mam_id" && !v.trim().is_empty()) {
                    self.session.set("mam_id", sent.trim_start_matches("mam_id="));
                }
                // Prowlarr asks the user's class after every answer with data, kept an hour.
                match (rows, MyAnonamouse::class_at(self.session, self.now)) {
                    (None, _) => self.result = Some(Ok(Outcome::default())),
                    (Some(rows), Some(vip)) => self.result = Some(self.finish(rows, vip)),
                    (Some(rows), None) => {
                        self.rows = Some(rows);
                        self.state = State::AskClass;
                    }
                }
            }
            Err(e) => {
                // An answer of another status than 200 or 403, or not JSON, forgets the kept
                // `mam_id`: the setting's is sent next (Prowlarr's; a 429 or 5xx is the
                // transport's failure and keeps it).
                if ((400..=499).contains(&resp.status) && !matches!(resp.status, 403 | 429))
                    || (resp.status == 200 && !is_json(&resp))
                {
                    forget_cookies(self.session);
                }
                self.result = Some(Err(e));
            }
        }
    }

    /// The user's class: VIP when `classname` is one of [`VIP_CLASSES`]. Not answered (an error,
    /// a page that is not the user's data) the torrents are read as for a user who is no VIP
    /// and nothing is kept (EXPLAINED `myanonamouse-class`: Prowlarr fails the search).
    fn feed_class(&mut self, resp: Response) {
        self.state = State::Done;
        let class = (200..=299).contains(&resp.status).then(|| user_class(&resp.body)).flatten();
        if let Some(vip) = class {
            self.session.set(CLASS_KEPT_AS, &format!("{}:{}", u8::from(vip), self.now.0));
        }
        let rows = self.rows.take().unwrap_or_default();
        self.result = Some(self.finish(rows, class.unwrap_or(false)));
    }

    fn finish(&self, rows: Vec<Torrent>, vip: bool) -> Result<Outcome, SearchError> {
        let mut releases = Releases::default();
        releases.reserve(rows.len(), 256);
        let mut tally = Rows::default();
        for row in rows {
            if let Some(Some((release, peers))) = tally.count(release_of(self.t, row, vip, &self.categories))? {
                releases.push_with_peers(&release, peers);
            }
        }
        tally.end(releases)
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    pub fn session(&self) -> &Session {
        self.session
    }
}

/// The session as the test starts it (Prowlarr's test sends the setting's `mam_id`, observed
/// `cookie-rotated`), and after an answer that is not the site's: the cookies forgotten, the
/// user's class kept (Prowlarr keeps it apart from them, observed `c-html`).
pub(crate) fn forget_cookies(session: &mut Session) {
    let class = session.cookies().iter().find(|(n, _)| n == CLASS_KEPT_AS).cloned();
    session.clear();
    if let Some((n, v)) = class {
        session.set(&n, &v);
    }
}

/// Whether the user's data names a VIP class; none when it is not the user's data, a
/// `classname` that is no text included (Prowlarr 3.1 fails the add on a number, `class-number`).
fn user_class(body: &[u8]) -> Option<bool> {
    let text = String::from_utf8_lossy(body);
    let v: serde_json::Value = serde_json::from_str(&crate::torrentday::relaxed(&text)).ok()?;
    let o = v.as_object()?;
    let class = o.iter().find(|(k, _)| k.eq_ignore_ascii_case("classname")).map(|(_, v)| v);
    match class {
        Some(serde_json::Value::String(s)) => Some(VIP_CLASSES.iter().any(|c| c.eq_ignore_ascii_case(s.trim()))),
        None | Some(serde_json::Value::Null) => Some(false),
        Some(_) => None,
    }
}

/// A JSON value as Prowlarr's typed reader meets it.
#[derive(Debug, Default)]
enum Scalar {
    #[default]
    Missing,
    Null,
    Bool(bool),
    Int(i64),
    /// A number with a fraction or beyond 64 bits.
    Float,
    Text(String),
    /// A list or an object.
    Other,
}

impl<'de> serde::Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Scalar;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Scalar, E> {
                Ok(Scalar::Null)
            }
            fn visit_none<E>(self) -> Result<Scalar, E> {
                Ok(Scalar::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Scalar, E> {
                Ok(Scalar::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Scalar, E> {
                Ok(Scalar::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Scalar, E> {
                Ok(i64::try_from(v).map_or(Scalar::Float, Scalar::Int))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Scalar, E> {
                Ok(Scalar::Float)
            }
            fn visit_str<E>(self, v: &str) -> Result<Scalar, E> {
                Ok(Scalar::Text(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Scalar, E> {
                Ok(Scalar::Text(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Scalar, A::Error> {
                while a.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(Scalar::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Scalar, A::Error> {
                while a.next_entry::<de::IgnoredAny, de::IgnoredAny>()?.is_some() {}
                Ok(Scalar::Other)
            }
        }
        d.deserialize_any(V)
    }
}

impl Scalar {
    /// A title from its JSON text, a number as the site wrote it: .NET reads a number into a
    /// `string` property as written, so a title such as `1984` is kept (`title-number`), also
    /// beyond 64 bits (`title-big`: `12345678901234567890`, not `1.2345678901234567e19`) and
    /// with a fraction or an exponent (`2.50`, `1E3`, not `2.5`, `1000.0`).
    fn number_as_written(raw: &str) -> serde_json::Result<Scalar> {
        match raw.as_bytes().first() {
            Some(b'-' | b'0'..=b'9') => Ok(Scalar::Text(raw.to_string())),
            _ => serde_json::from_str(raw),
        }
    }

    /// A `string` property as System.Text.Json reads it (Prowlarr 3.1): a text as it is;
    /// missing or null is none; a number, a boolean, a list or an object fails
    /// (`description-number`, `lang-number`, `size-number`, `title-bool`, `title-object`; a
    /// title's number is already its text, [`Scalar::number_as_written`]).
    fn text(self, field: &str) -> Result<Option<String>, SearchError> {
        match self {
            Scalar::Missing | Scalar::Null => Ok(None),
            Scalar::Text(s) => Ok(Some(s)),
            _ => Err(SearchError::Row(format!("`{field}` is not a text"))),
        }
    }

    /// An `int` property: missing is 0 (`id-missing`: `t/0`, `files-missing`); null, an empty
    /// text, any number with a fraction or an exponent, a boolean or a number beyond 32 bits
    /// fails (`id-null`, `seeders-empty`, `id-float`, `cat-float`: `41.0`, `seeders-big`); a
    /// text of digits is read (`id-string`, `completed-string`), not with spaces
    /// (`cat-padded`).
    fn int32(self, field: &str) -> Result<i32, SearchError> {
        let bad = || SearchError::Row(format!("`{field}` is not a whole number"));
        match self {
            Scalar::Missing => Ok(0),
            Scalar::Int(n) => i32::try_from(n).map_err(|_| bad()),
            Scalar::Text(t) => {
                let digits = t.strip_prefix('-').unwrap_or(&t);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad());
                }
                t.parse::<i32>().map_err(|_| bad())
            }
            _ => Err(bad()),
        }
    }

    /// A `bool` property: missing is false; `true`, `false`, 0 and 1 are read (`rows`,
    /// `vip-true`); any other number, null or a text fails (`vip-two`, `free-float`: `1.0`,
    /// `vip-null`, `vip-string`: `1`, `vip-string-true`, `free-string-zero`, `vip-text`).
    fn flag(self, field: &str) -> Result<bool, SearchError> {
        match self {
            Scalar::Missing => Ok(false),
            Scalar::Bool(b) => Ok(b),
            Scalar::Int(0) => Ok(false),
            Scalar::Int(1) => Ok(true),
            _ => Err(SearchError::Row(format!("`{field}` is not a boolean"))),
        }
    }
}

/// A torrent's fields Prowlarr reads, each key's last value, keys in any case (`keys-case`).
#[derive(Debug, Default)]
struct Torrent {
    id: Scalar,
    title: Scalar,
    author: Scalar,
    description: Scalar,
    lang: Scalar,
    filetype: Scalar,
    vip: Scalar,
    free: Scalar,
    personal: Scalar,
    free_vip: Scalar,
    category: Scalar,
    added: Scalar,
    grabs: Scalar,
    seeders: Scalar,
    leechers: Scalar,
    files: Scalar,
    size: Scalar,
    /// Not an object: a row that cannot be read (`data-numbers`, `data-null-row`).
    not_object: bool,
}

impl<'de> serde::Deserialize<'de> for Torrent {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Torrent;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a torrent")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Torrent, A::Error> {
                let mut t = Torrent::default();
                while let Some(key) = a.next_key::<String>()? {
                    let slot = match key.to_ascii_lowercase().as_str() {
                        "id" => &mut t.id,
                        "title" => {
                            t.title =
                                Scalar::number_as_written(a.next_value::<&'de serde_json::value::RawValue>()?.get())
                                    .map_err(de::Error::custom)?;
                            continue;
                        }
                        "author_info" => &mut t.author,
                        "description" => &mut t.description,
                        "lang_code" => &mut t.lang,
                        "filetype" => &mut t.filetype,
                        "vip" => &mut t.vip,
                        "free" => &mut t.free,
                        "personal_freeleech" => &mut t.personal,
                        "fl_vip" => &mut t.free_vip,
                        "category" => &mut t.category,
                        "added" => &mut t.added,
                        "times_completed" => &mut t.grabs,
                        "seeders" => &mut t.seeders,
                        "leechers" => &mut t.leechers,
                        "numfiles" => &mut t.files,
                        "size" => &mut t.size,
                        _ => {
                            a.next_value::<de::IgnoredAny>()?;
                            continue;
                        }
                    };
                    *slot = a.next_value()?;
                }
                Ok(t)
            }
            fn visit_unit<E>(self) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_none<E>(self) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_bool<E>(self, _: bool) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_i64<E>(self, _: i64) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_u64<E>(self, _: u64) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_f64<E>(self, _: f64) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_str<E>(self, _: &str) -> Result<Torrent, E> {
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Torrent, A::Error> {
                while a.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(Torrent { not_object: true, ..Torrent::default() })
            }
        }
        d.deserialize_any(V)
    }
}

/// The answer's `data`: absent or null, a list, or something else.
#[derive(Debug, Default)]
enum Data {
    #[default]
    None,
    List(Vec<Torrent>),
    Other,
}

#[derive(Debug, Default)]
struct Answer {
    error: Scalar,
    message: Scalar,
    data: Data,
    /// Not an object (`list`, `null`).
    not_object: bool,
}

impl<'de> serde::Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        struct DataV;
        impl<'de> Visitor<'de> for DataV {
            type Value = Data;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of torrents")
            }
            fn visit_unit<E>(self) -> Result<Data, E> {
                Ok(Data::None)
            }
            fn visit_none<E>(self) -> Result<Data, E> {
                Ok(Data::None)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Data, A::Error> {
                let mut rows = Vec::new();
                while let Some(t) = a.next_element::<Torrent>()? {
                    rows.push(t);
                }
                Ok(Data::List(rows))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Data, A::Error> {
                while a.next_entry::<de::IgnoredAny, de::IgnoredAny>()?.is_some() {}
                Ok(Data::Other)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Data, E> {
                Ok(Data::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Data, E> {
                Ok(Data::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Data, E> {
                Ok(Data::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Data, E> {
                Ok(Data::Other)
            }
            fn visit_str<E>(self, _: &str) -> Result<Data, E> {
                Ok(Data::Other)
            }
        }
        struct DataSeed;
        impl<'de> de::DeserializeSeed<'de> for DataSeed {
            type Value = Data;
            fn deserialize<D2: Deserializer<'de>>(self, d: D2) -> Result<Data, D2::Error> {
                d.deserialize_any(DataV)
            }
        }
        impl<'de> Visitor<'de> for V {
            type Value = Answer;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("the site's answer")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut out = Answer::default();
                while let Some(key) = a.next_key::<String>()? {
                    match key.to_ascii_lowercase().as_str() {
                        "error" => out.error = a.next_value()?,
                        "message" => out.message = a.next_value()?,
                        "data" => out.data = a.next_value_seed(DataSeed)?,
                        _ => {
                            a.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(out)
            }
            fn visit_unit<E>(self) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_none<E>(self) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_bool<E>(self, _: bool) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_i64<E>(self, _: i64) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_u64<E>(self, _: u64) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_f64<E>(self, _: f64) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_str<E>(self, _: &str) -> Result<Answer, E> {
                Ok(Answer { not_object: true, ..Answer::default() })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                while a.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(Answer { not_object: true, ..Answer::default() })
            }
        }
        d.deserialize_any(V)
    }
}

/// The answer's torrents (none: `Nothing returned`), or why it cannot be read: a type that does
/// not name JSON (`html-json`, `text-json`; any case and parameters taken, EXPLAINED
/// `myanonamouse-json-type`), a body that is not UTF-8 JSON as System.Text.Json reads it with
/// Prowlarr's settings (Prowlarr 3.1: comments, single quotes, Latin-1 bytes, a byte-order mark
/// or anything after the value fail: `comment`, `single-quotes`, `latin1`, `bom`, `trailing`),
/// not an object (`list`, `null`), or no `data` (`object-empty`, `message`, `error-other`).
fn read(resp: &Response) -> Result<Option<Vec<Torrent>>, SearchError> {
    if !is_json(resp) {
        return Err(SearchError::Response(format!(
            "Unexpected response header {} from indexer request, expected application/json",
            resp.header("content-type").unwrap_or("")
        )));
    }
    let answer: Answer = crate::strict::from_slice_trailing(&resp.body)
        .map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))?;
    if answer.not_object {
        return Err(SearchError::Response("not the site's answer".into()));
    }
    let error = answer.error.text("error")?.unwrap_or_default();
    if error.get(..24).is_some_and(|p| p.eq_ignore_ascii_case("Nothing returned, out of")) {
        return Ok(None);
    }
    match answer.data {
        Data::List(rows) => Ok(Some(rows)),
        Data::Other => Err(SearchError::Response("the answer's `data` is not a list of torrents".into())),
        Data::None => {
            let message = answer
                .message
                .text("message")?
                .filter(|m| !m.is_empty())
                .or_else(|| Some(error).filter(|e| !e.trim().is_empty()));
            Err(SearchError::Response(format!(
                "Unexpected response content from indexer request: {}",
                message.as_deref().unwrap_or("Check the logs for more information.")
            )))
        }
    }
}

/// A torrent's release and peers; none when a filter drops it. In Prowlarr's order of
/// conversion, each failing the torrent where Prowlarr's fails the search.
fn release_of(
    t: &MyAnonamouse,
    row: Torrent,
    vip_user: bool,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    if row.not_object {
        return Err(SearchError::Row("a torrent that is not an object".into()));
    }
    let id = row.id.int32("id")?;
    let title = row.title.text("title")?;
    // An object or list where the text should be is no author (EXPLAINED
    // `myanonamouse-author-info`, `author-object`).
    let author_info = match row.author {
        Scalar::Other => None,
        a => a.text("author_info")?,
    };
    let description = row.description.text("description")?;
    let lang = row.lang.text("lang_code")?;
    let filetype = row.filetype.text("filetype")?;
    let vip = row.vip.flag("vip")?;
    let free = row.free.flag("free")?;
    let personal = row.personal.flag("personal_freeleech")?;
    let free_vip = row.free_vip.flag("fl_vip")?;
    let category = match row.category {
        Scalar::Missing => None,
        c => Some(c.int32("category")?.to_string()),
    };
    let added = row.added.text("added")?;
    let grabs = row.grabs.int32("times_completed")?;
    let seeders = row.seeders.int32("seeders")?;
    let leechers = row.leechers.int32("leechers")?;
    let files = row.files.int32("numfiles")?;
    let size = row.size.text("size")?;
    let published = added
        .as_deref()
        .and_then(added_date)
        .ok_or_else(|| SearchError::Row(format!("`added` {added:?} is not a date")))?;
    let size = dredgr_engine::release::parse_size(
        size.as_deref().ok_or_else(|| SearchError::Row("a torrent without `size`".into()))?,
    )
    .map_err(|e| SearchError::Row(e.to_string()))?;
    let categories = category.as_deref().map(|c| t.caps.map.release_categories(c)).unwrap_or_default();
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // The title: the site's, its authors, its language and file type, `[VIP]` (`rows`).
    let mut name = title.clone().unwrap_or_default();
    let authors = author_info.as_deref().and_then(authors_of).filter(|a| !a.trim().is_empty());
    if let Some(a) = &authors {
        name.push_str(" by ");
        name.push_str(a);
    }
    let flags: Vec<String> =
        [lang, filetype.map(|f| upper(&f))].into_iter().flatten().filter(|f| !f.is_empty()).collect();
    if !flags.is_empty() {
        name.push_str(" [");
        name.push_str(&flags.join(" / "));
        name.push(']');
    }
    if vip {
        name.push_str(" [VIP]");
    }
    let freeleech = free || personal || (vip_user && free_vip);
    let details = format!("{}t/{id}", t.base);
    let mut download = format!("{}tor/download.php?tid={id}", t.base);
    if t.wedge && !freeleech {
        download.push_str("&fl=1");
    }
    let release = Release {
        title: name,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories,
        size: Some(size),
        // A count below 0 is 0 (EXPLAINED `myanonamouse-out-of-range`: Prowlarr writes it).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        description,
        author: authors,
        book_title: title,
        download_volume_factor: Some(if freeleech { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (`peers-sum`); below 0 is 0.
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// Whether the answer's type names JSON, in any case.
fn is_json(resp: &Response) -> bool {
    resp.header("content-type").is_some_and(crate::names_json)
}

/// The authors of `author_info`, a JSON object of names in a text: the first five values in
/// the site's order, HTML entities decoded, joined by `, ` (`rows`; a key twice keeps its
/// place and its last value, `author-twice`; null is an empty name, `author-null-value`).
/// Anything else is no author (EXPLAINED `myanonamouse-author-info`: Prowlarr fails the search
/// on `[]`, a list, plain text, a nested value or a number, `author-number-value`).
fn authors_of(info: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&crate::torrentday::relaxed(info)).ok()?;
    let entries = ordered_entries(info)?;
    if !v.is_object() {
        return None;
    }
    let mut names: Vec<(String, String)> = Vec::new();
    for (k, value) in entries {
        let name = match value {
            serde_json::Value::Null => String::new(),
            serde_json::Value::String(s) => dredgr_engine::filter::html_decode(&s),
            _ => return None,
        };
        match names.iter_mut().find(|(n, _)| *n == k) {
            Some(slot) => slot.1 = name,
            None => names.push((k, name)),
        }
    }
    Some(names.iter().take(5).map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", "))
}

/// An object's entries in the order written, keys given twice each time.
fn ordered_entries(text: &str) -> Option<Vec<(String, serde_json::Value)>> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<(String, serde_json::Value)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(e) = a.next_entry::<String, serde_json::Value>()? {
                out.push(e);
            }
            Ok(out)
        }
    }
    let mut d = serde_json::Deserializer::from_str(text);
    let out = d.deserialize_map(V).ok()?;
    d.end().ok()?;
    Some(out)
}

/// .NET's `ToUpper` of a file type: each character's single upper case, one that has none of
/// one character kept (`filetype-case`: `straße` is `STRAßE`).
fn upper(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

/// `added` as Prowlarr reads it: exactly `yyyy-MM-dd HH:mm:ss`, in UTC (`rows`); anything
/// else is no date (`added-iso`, `added-short`, `added-spaces`, `added-zone`).
fn added_date(text: &str) -> Option<Timestamp> {
    let b = text.as_bytes();
    if b.len() != 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        b[r.clone()].iter().all(u8::is_ascii_digit).then(|| text[r].parse().ok()).flatten()
    };
    let (y, mo, d, h, mi, s) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y == 0 || !(1..=12).contains(&mo) || d == 0 || d > days_in[(mo - 1) as usize] || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    Some(Timestamp(days_from_civil(i64::from(y), mo, d) * 86_400 + i64::from(h * 3600 + mi * 60 + s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mam(settings: &[(&str, &str)]) -> MyAnonamouse {
        let mut all = vec![("mamId", "m-1")];
        all.extend_from_slice(settings);
        MyAnonamouse::new("https://mam.example/".into(), |k| {
            all.iter().rev().find(|(n, _)| *n == k).map_or("", |(_, v)| v)
        })
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    const COMMON: &str = "&tor[srchIn][title]=true&tor[srchIn][author]=true&tor[srchIn][narrator]=true&tor[searchIn]=torrents&tor[sortType]=default";

    /// The searches Prowlarr sent (golden `native/myanonamouse.json`, `modes-*`, `cats-*`,
    /// `paging`, `search-in`, `type-*`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = mam(&[]);
        let url = |q: &Query| {
            t.search_url(q)
                .map(|u| u.trim_start_matches("https://mam.example/tor/js/loadSearchJSONbasic.php?").to_string())
        };
        assert_eq!(
            url(&q(SearchType::Search, None)),
            Some(format!(
                "tor[text]=&tor[searchType]=all{COMMON}&tor[startNumber]=0&perpage=100&thumbnails=1&description=1&tor[cat][]=0"
            ))
        );
        let special =
            url(&q(SearchType::Search, Some("Ender's Game: Part 2 (x) & co +1 \"quoted\" a’b–c 100% [y] ;=")))
                .expect("asked");
        assert!(special.starts_with("tor[text]=Ender+s+Game+Part+2+x+co+1+quoted+a+b+c+100+y&"), "{special}");
        let accent = url(&q(SearchType::Search, Some("Café Łódź x_y 2²"))).expect("asked");
        assert!(accent.starts_with("tor[text]=Caf%C3%A9+%C5%81%C3%B3d%C5%BA+x_y+2&"), "{accent}");
        assert_eq!(url(&q(SearchType::Search, Some("!!! ---"))), None);
        assert_eq!(url(&Query { author: Some("Frank Herbert".into()), ..q(SearchType::Book, None) }), None);
        assert_eq!(url(&q(SearchType::Movie, Some("Dune"))), None);
        let cats = url(&Query { categories: vec![2000, 7010], ..q(SearchType::Search, None) }).expect("asked");
        assert!(cats.ends_with("&tor[cat][0]=79"), "{cats}");
        assert_eq!(url(&Query { categories: vec![2000], ..q(SearchType::Search, None) }), None);
        let custom = url(&Query { categories: vec![100_041, 100_013], ..q(SearchType::Search, None) }).expect("asked");
        assert!(custom.ends_with("&tor[cat][0]=13&tor[cat][1]=41"), "{custom}");
        let paged = url(&Query {
            limit: Some(50),
            offset: Some(100),
            minsize: Some(1000),
            maxsize: Some(2000),
            ..q(SearchType::Search, None)
        })
        .expect("asked");
        assert!(
            paged.contains("&tor[startNumber]=100&perpage=50&")
                && paged.ends_with("&tor[cat][]=0&tor[minSize]=1000&tor[maxSize]=2000&tor[unit]=1"),
            "{paged}"
        );
        let t = mam(&[
            ("searchInDescription", "true"),
            ("searchInSeries", "true"),
            ("searchInFilenames", "true"),
            ("searchLanguages", "37,1,52"),
            ("searchType", "3"),
        ]);
        let all = t.search_url(&q(SearchType::Search, Some("Dune"))).expect("asked");
        assert!(all.contains("tor[searchType]=fl-VIP&"), "{all}");
        assert!(all.ends_with("&tor[srchIn][description]=true&tor[srchIn][series]=true&tor[srchIn][filenames]=true&tor[browse_lang][0]=37&tor[browse_lang][1]=1&tor[browse_lang][2]=52&tor[cat][]=0"), "{all}");
    }

    #[test]
    fn the_setting_is_the_cookie() {
        assert_eq!(cookie_value("  abc  "), "abc");
        assert_eq!(cookie_value("mam_id=abc"), "abc");
        let t = mam(&[]);
        let mut s = Session::new();
        assert_eq!(t.cookie(&s), "mam_id=m-1");
        s.set("mam_id", "m-2");
        assert_eq!(t.cookie(&s), "mam_id=m-2");
    }

    fn rows(body: &str, vip: bool) -> Result<Vec<Release>, SearchError> {
        let t = mam(&[("useFreeleechWedge", "true")]);
        let resp = Response {
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        let rows = read(&resp)?.unwrap_or_default();
        let mut out = Vec::new();
        for r in rows {
            if let Some((rel, _)) = release_of(&t, r, vip, &[])? {
                out.push(rel);
            }
        }
        Ok(out)
    }

    /// Torrents read as Prowlarr reads them (`rows`, `wedge`, `wedge-vip`, the variants).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let row = r#"{"data": [{"id": "4101", "title": "Dune", "author_info": "{\"1\":\"Tom &amp; Jerry\",\"2\":null,\"1\":\"Frank\"}", "lang_code": "ENG", "filetype": "straße", "vip": 1, "free": 0, "fl_vip": true, "category": 41, "added": "2026-11-20 12:34:56", "seeders": -3, "leechers": 4, "size": "1.2 GiB"}]}"#;
        let r = &rows(row, false).expect("read")[0];
        assert_eq!(r.title, "Dune by Frank,  [ENG / STRAßE] [VIP]");
        assert_eq!(r.download.as_deref(), Some("https://mam.example/tor/download.php?tid=4101&fl=1"));
        assert_eq!((r.seeders, r.size, r.published), (Some(0), Some(1_288_490_188), Timestamp(1_795_178_096)));
        assert_eq!(r.download_volume_factor, Some(1.0));
        let r = &rows(row, true).expect("read")[0];
        assert_eq!(
            (r.download_volume_factor, r.download.as_deref()),
            (Some(0.0), Some("https://mam.example/tor/download.php?tid=4101"))
        );
        for bad in [
            r#""vip": "1""#,
            r#""vip": null"#,
            r#""id": 1.5"#,
            r#""seeders": """#,
            r#""title": {}"#,
            r#""added": "2026-11-20T12:34:56""#,
        ] {
            let body = row.replacen("\"size\": \"1.2 GiB\"", &format!("\"size\": \"1.2 GiB\", {bad}"), 1);
            assert!(matches!(rows(&body, false), Err(SearchError::Row(_))), "{bad}");
        }
        // A title the site writes as a number is its text as written (`title-number`, `title-big`);
        // a boolean fails its torrent (`title-bool`).
        let body = row.replacen("\"title\": \"Dune\"", "\"title\":true", 1);
        assert!(matches!(rows(&body, false), Err(SearchError::Row(_))), "title true");
        for (title, read) in [
            ("1984", "1984"),
            ("12345678901234567890", "12345678901234567890"),
            (" -2.50", "-2.50"),
            ("1E3", "1E3"),
            ("null", ""),
        ] {
            let body = row.replacen("\"title\": \"Dune\"", &format!("\"title\":{title}"), 1);
            let r = &rows(&body, false).expect(title)[0];
            assert_eq!(r.title.split(" by ").next(), Some(read), "{title}");
        }
        assert_eq!(rows(r#"{"error": "Nothing returned, out of 3", "data": [1]}"#, false).expect("none").len(), 0);
        assert!(rows(r#"{"error": "Error, you are not signed in"}"#, false).is_err());
        assert_eq!(authors_of("[]"), None);
        assert_eq!(authors_of("{}").as_deref(), Some(""));
        assert_eq!(added_date("2026-02-29 00:00:00"), None);
    }
}
