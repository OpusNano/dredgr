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

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{FixedZone, Timestamp};

    use super::*;

    static UTC: FixedZone = FixedZone(0);

    fn hp(user: &'static str, pass: &'static str) -> Headphones {
        Headphones::new("https://indexer.codeshy.com/".into(), move |k| match k {
            "username" => user,
            "password" => pass,
            _ => "",
        })
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn url(t: &Headphones, q: &Query) -> Option<String> {
        t.search_request(q).map(|r| r.url)
    }

    /// The searches as Prowlarr sends them (observed `modes-*`, `cats`, `paging`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = hp("u", "p");
        let base = format!("https://indexer.codeshy.com/api?t=search&extended=1&apikey={APP_KEY}&");
        let with_cat =
            |cat: &str| format!("https://indexer.codeshy.com/api?t=search&extended=1&cat={cat}&apikey={APP_KEY}&");
        let term = |kind, q: &str| Query { kind, q: Some(q.into()), ..Query::default() };
        assert_eq!(url(&t, &Query::default()), Some(base.clone()), "the latest: the `&` kept");
        for (q, sent) in [
            ("Some Album", "q=Some+Album"),
            ("  lead  and   trail  ", "q=lead++and+++trail"),
            ("AC+DC", "q=AC+DC"),
            ("Re\u{2014}Zero", "q=Re%E2%80%94Zero"),
            ("e\u{301}a", "q=e%CC%81a"),
            ("   ", ""),
        ] {
            assert_eq!(url(&t, &term(SearchType::Search, q)), Some(format!("{base}{sent}")), "{q}");
        }
        assert_eq!(url(&t, &term(SearchType::Music, "Some Album")), Some(format!("{base}q=Some+Album")));
        let artist = Query { kind: SearchType::Music, artist: Some("Some Artist".into()), ..Query::default() };
        assert_eq!(url(&t, &artist), None, "music takes only the term");
        for kind in [SearchType::Tv, SearchType::Movie, SearchType::Book] {
            assert_eq!(url(&t, &term(kind, "x")), None, "{kind:?}: nothing asked");
        }
        let cats = |c: &[u32]| url(&t, &Query { q: Some("Album".into()), categories: c.to_vec(), ..Query::default() });
        assert_eq!(cats(&[3000]), Some(format!("{}q=Album", with_cat("3000"))), "a parent as asked");
        assert_eq!(cats(&[3010, 3010]), Some(format!("{}q=Album", with_cat("3010"))), "each once");
        assert_eq!(cats(&[2000, 3010]), Some(format!("{}q=Album", with_cat("2000,3010"))), "the app's as written");
        for c in [3020, 2000, 100_001] {
            assert_eq!(cats(&[c]), None, "{c}: not mapped, nothing asked");
        }
        let paged = |limit, offset| url(&t, &Query { q: Some("Album".into()), limit, offset, ..Query::default() });
        assert_eq!(paged(Some(50), Some(100)), Some(format!("{base}q=Album&limit=50&offset=100")));
        assert_eq!(
            paged(Some(0), Some(0)),
            Some(format!("{base}q=Album&offset=0")),
            "a limit of 0 left out, an offset of 0 sent"
        );
        assert_eq!(url(&t, &Query { offset: Some(200), ..Query::default() }), Some(format!("{base}offset=200")));
    }

    /// The credentials as written, UTF-8, on every request (observed `creds-odd`).
    #[test]
    fn credentials_are_basic_as_written() {
        let t = hp(" dredgr user ", "p\u{e4}ss:w\u{20ac}rd \u{65e5}");
        let r = t.search_request(&Query::default()).expect("asked");
        assert!(
            r.headers.contains(&("Authorization".into(), "Basic IGRyZWRnciB1c2VyIDpww6Rzczp34oKscmQg5pel".into())),
            "{:?}",
            r.headers
        );
        assert!(t.secrets().contains(&" dredgr user "));
    }

    fn feed(items: &str) -> Vec<u8> {
        format!("<?xml version=\"1.0\"?><rss version=\"2.0\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"><channel>{items}</channel></rss>").into_bytes()
    }

    fn item(guid: &str, title: &str, cat: &str) -> String {
        format!(
            "<item><title>{title}</title><guid>{guid}</guid><pubDate>Mon, 01 Apr 2024 12:00:00 +0000</pubDate><enclosure url=\"https://indexer.codeshy.com/getnzb/{guid}.nzb\" length=\"5\" type=\"application/x-nzb\"/><newznab:attr name=\"category\" value=\"{cat}\"/></item>"
        )
    }

    fn answer(status: u16, content_type: &str, body: Vec<u8>) -> Result<Outcome, SearchError> {
        let t = hp("u", "p");
        let q = Query::default();
        let mut run = t.search(&q, clock());
        let Step::Request(_) = run.step() else { panic!("asks") };
        run.feed(Response { status, headers: vec![("content-type".into(), content_type.into())], body });
        let Step::Done(out) = run.step() else { panic!("done") };
        out
    }

    /// Items: the mappings' categories, a guid twice and a blank title left out (observed
    /// `shapes`); an HTTP error naming XML read as the feed (`e403-xml-feed`, `e500-xml-error`).
    #[test]
    fn answers_are_read_as_observed() {
        let body = feed(
            &[
                item("a", "First", "3040"),
                item("b", " ", "3000"),
                item("a", "Again", "3000"),
                item("c", "Other", "abc"),
            ]
            .concat(),
        );
        let got = answer(200, "application/rss+xml", body.clone()).expect("read");
        let titles: Vec<&str> = got.releases.iter().map(|r| r.title()).collect();
        assert_eq!(titles, ["First"]);
        assert_eq!(got.releases.iter().next().map(|r| r.categories().to_vec()), Some(vec![3040]));
        assert_eq!(
            answer(403, "application/rss+xml", body.clone()).map(|o| o.releases.len()),
            Ok(1),
            "a 403 feed read"
        );
        assert!(matches!(answer(403, "text/html", body), Err(SearchError::Status(403))));
        let error = |code: &str, d: &str| {
            format!("<?xml version=\"1.0\"?><error code=\"{code}\" description=\"{d}\"/>").into_bytes()
        };
        assert!(
            matches!(answer(500, "text/xml", error("300", "Internal error")), Err(SearchError::Response(m)) if m.contains("Internal error"))
        );
        assert!(matches!(
            answer(200, "text/xml", error("500", "Request limit reached")),
            Err(SearchError::RequestLimit(429))
        ));
        assert!(matches!(answer(204, "application/rss+xml", Vec::new()), Err(SearchError::Status(204))));
    }
}
