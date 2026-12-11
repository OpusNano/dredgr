//! Headphones VIP, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Headphones/`
//! speaks (read as data, the custom-code rule): a private Usenet indexer for music, a Newznab API
//! behind HTTP Basic credentials and Headphones' fixed application key. Checked against Prowlarr
//! in the mock: goldens `native/headphones.json` and `headphones-clock.json` (`cargo xt compare
//! native headphones`), replayed by `compare_native::replay`.
//!
//! - Search: `GET <base>api?t=search&extended=1[&cat=..]&apikey=<APP_KEY>&[q=..][&limit=..]
//!   [&offset=..]` (the `&` after the key also without parameters): the app's categories as it
//!   names them, each once, when one of them is mapped (otherwise nothing is asked); the term
//!   trimmed, a `+` in it a space (Prowlarr sends `%20` text, EXPLAINED `headphones-plus-term`);
//!   a limit above 0; an offset, 0 too. Music takes only the term (an artist or album asks
//!   nothing); TV, film and book searches ask nothing. Every request carries the user's
//!   credentials as written, UTF-8, as `Authorization: Basic`.
//! - Answer: a Newznab RSS feed read by Generic Newznab's reader (its declared differences
//!   hold here too), the categories through the three mappings (Audio, MP3, Lossless); an HTTP
//!   error whose content type names XML read as a feed too (an `<error>` its failure, items
//!   answered); a guid twice: the first kept; a blank title left out.
//! - Grab: the app is sent to the enclosure's link (Prowlarr's 301, the site not asked; the
//!   server's, `api::grab`), as NZBIndex's.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{self, Caps, FeedError, Mode, Protocol};
use dredgr_engine::release::Releases;
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Setting, SettingKind, Spec};

pub const SPEC: Spec = Spec {
    id: "headphones",
    name: "Headphones VIP",
    implementation: "Headphones",
    description: "A Private Usenet indexer for music",
    language: "en-US",
    links: &["https://indexer.codeshy.com/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-add-empty",
        "headphones-plus-term",
        "headphones-401-once",
        "headphones-astral-title",
        "headphones-standard-categories",
        "headphones-stable-guid",
        "headphones-enclosure-type",
        "headphones-generic-reader",
        "headphones-not-rss",
        "headphones-bom",
        "headphones-bad-usenetdate",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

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
];

/// Headphones' application key, sent as `apikey` by every request: the same for every user
/// (Prowlarr's `HeadphonesSettings` default, not a setting), public in Headphones' and
/// Prowlarr's source; the user is known by the Basic credentials.
pub const APP_KEY: &str = "964d601959918a578a670984bdee9357";

/// Least time between two requests: Prowlarr's default (Headphones sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

/// Prowlarr's mappings: (site id, standard category).
const CATEGORIES: &[(&str, u32)] = &[("3000", 3000), ("3010", 3010), ("3040", 3040)];

#[derive(Debug)]
pub struct Headphones {
    pub(crate) base: String,
    user: String,
    pass: String,
    authorization: String,
    /// Generic Newznab's request and reader, at the site's API with the application key.
    feed: newznab::Indexer,
}

impl Headphones {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Headphones {
        let q = || Mode { params: vec!["q"] };
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: None,
                desc: None,
                default: false,
            })
            .collect();
        let caps = Caps { search: q(), music: q(), map: CategoryMap { mappings }, ..Caps::default() };
        let settings = newznab::Settings {
            protocol: Protocol::Usenet,
            base_url: base.clone(),
            api_path: "/api".into(),
            api_key: Some(APP_KEY.into()),
            additional: None,
        };
        let (user, pass) = (get("username").to_string(), get("password").to_string());
        let authorization = basic(&user, &pass);
        Headphones { base, user, pass, authorization, feed: newznab::Indexer { settings, caps } }
    }

    pub(crate) fn caps(&self) -> &Caps {
        &self.feed.caps
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        [self.user.as_str(), self.pass.as_str(), self.authorization.as_str()]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect()
    }

    fn with_credentials(&self, mut r: Request) -> Request {
        r.headers.push(("Authorization".into(), self.authorization.clone()));
        r
    }

    /// The search's request; none when the site is not asked (a mode, parameter or category the
    /// caps lack).
    pub fn search_request(&self, q: &Query) -> Option<Request> {
        if matches!(q.kind, SearchType::Tv | SearchType::Movie | SearchType::Book) || self.feed.caps.answers_empty(q) {
            return None;
        }
        let mut url = format!("{}/api?t=search&extended=1", self.base.trim_end_matches('/'));
        let mut cats: Vec<u32> = Vec::with_capacity(q.categories.len());
        for &c in &q.categories {
            if !cats.contains(&c) {
                cats.push(c);
            }
        }
        if !cats.is_empty() {
            url.push_str("&cat=");
            url.push_str(&cats.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
        }
        url.push_str("&apikey=");
        url.push_str(APP_KEY);
        url.push('&');
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(term) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            params.push(("q", term.replace('+', " ")));
        }
        if let Some(l) = q.limit.filter(|&l| l > 0) {
            params.push(("limit", l.to_string()));
        }
        if let Some(o) = q.offset {
            params.push(("offset", o.to_string()));
        }
        for (n, (name, value)) in params.iter().enumerate() {
            if n > 0 {
                url.push('&');
            }
            url.push_str(name);
            url.push('=');
            newznab::push_query_encoded(value, &mut url);
        }
        Some(self.with_credentials(Request {
            method: Method::Get,
            url,
            headers: vec![("Accept".into(), newznab::ACCEPT.into())],
            body: None,
        }))
    }

    pub(crate) fn search<'a>(&'a self, query: &'a Query, clock: Clock<'a>) -> SearchRun<'a> {
        let request = self.search_request(query);
        let state = if request.is_some() { State::Ask } else { State::Done };
        SearchRun { t: self, query, request, hops: 0, state, result: None, clock }
    }
}

/// `Basic` credentials of `user` and `pass` as written.
fn basic(user: &str, pass: &str) -> String {
    format!("Basic {}", dredgr_engine::filter::base64_encode(format!("{user}:{pass}").as_bytes()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A failure of the feed as the search's.
fn failure(e: FeedError) -> SearchError {
    match e {
        FeedError::Status(s) => SearchError::Status(s),
        FeedError::RequestLimit => SearchError::RequestLimit(429),
        e => SearchError::Response(e.to_string()),
    }
}

/// Where a redirect sends `url`, when `resp` is one this request may still follow.
fn redirected(url: &str, resp: &Response, hops: u32) -> Option<String> {
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    ((300..=399).contains(&resp.status) && hops < MAX_REDIRECTS)
        .then(|| dredgr_engine::release::resolve_url(url, location))
}

pub struct SearchRun<'a> {
    t: &'a Headphones,
    query: &'a Query,
    request: Option<Request>,
    hops: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(self.request.clone().expect("a request to ask"))
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("Headphones: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "Headphones: an answer nobody asked for");
        self.state = State::Done;
        let request = self.request.as_mut().expect("the request asked");
        if let Some(next) = redirected(&request.url, &resp, self.hops) {
            self.hops += 1;
            request.url = next;
            self.state = State::Ask;
            return;
        }
        let url = request.url.clone();
        // An HTTP error naming XML is read as a feed (observed `e403-xml-feed`: its items
        // answered; `e500-xml-error`: its `<error>` the failure); any other fails on its status.
        let xml = resp.header("content-type").is_some_and(|t| t.contains("xml"));
        let resp =
            if resp.status != 200 && xml && !resp.body.is_empty() { Response { status: 200, ..resp } } else { resp };
        self.result = Some(
            self.t
                .feed
                .read(self.query, &resp, &url, &self.clock)
                .map(|mut releases: Releases| {
                    // A guid twice: the first kept; a blank title left out (observed `shapes`).
                    releases.retain_by_title(|t| !t.trim().is_empty());
                    releases.dedup_by_guid();
                    Outcome { releases, ..Outcome::default() }
                })
                .map_err(failure),
        );
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}
