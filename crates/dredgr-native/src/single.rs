//! The search of a tracker that asks one request: its redirects followed, an answer asked again
//! where the tracker's client does, the answer to it read by the tracker.

use dredgr_engine::date::Clock;
use dredgr_engine::release::Releases;
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::{Session, Steps, TrackerRun};

/// Redirects followed for one request, as .NET's client allows.
pub(crate) const MAX_REDIRECTS: u32 = 5;

/// A tracker whose search is one request.
pub(crate) trait OneRequest: Sync {
    /// The search's request; none when the site is not asked.
    fn request(&self, q: &Query) -> Option<Request>;
    /// Whether a redirect with this status is followed: any 3xx unless the tracker says
    /// otherwise.
    fn follows(&self, status: u16) -> bool {
        (300..=399).contains(&status)
    }
    /// Times a request answered with `status` is asked in all, at least 1.
    fn asks(&self, _status: u16) -> u32 {
        1
    }
    /// Whether an answer that is no redirect followed is read; one that is not fails on its
    /// status. A 200 unless the tracker says otherwise.
    fn reads(&self, resp: &Response) -> bool {
        resp.status == 200
    }
    /// Whether a 200 with this content type is read; one that is not fails as not JSON. Any
    /// type unless the tracker says otherwise.
    fn answers_json(&self, _content_type: Option<&str>) -> bool {
        true
    }
    /// The outcome kept from an earlier answer to a request for `url`, which is then not sent;
    /// none unless the tracker keeps answers.
    fn kept(&self, _url: &str, _query: &Query, _clock: &Clock<'_>) -> Option<Outcome> {
        None
    }
    /// An answer's outcome.
    fn read(&self, resp: Response, urls: Urls<'_>, query: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError>;
    /// An answer's outcome and why the indexer would be refused at its add, from that answer
    /// (the run's [`Steps::refusal`]); none unless the tracker says otherwise.
    fn read_refusal(
        &self,
        resp: Response,
        urls: Urls<'_>,
        query: &Query,
        clock: &Clock<'_>,
    ) -> (Result<Outcome, SearchError>, Option<String>) {
        (self.read(resp, urls, query, clock), None)
    }
}

/// The URL of the request an answer is to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Urls<'a> {
    /// As the tracker built it.
    pub built: &'a str,
    /// After its redirects.
    pub answered: &'a str,
}

/// The run of `t`'s search for `query`; `name` the tracker's, in messages (`Knaben`).
pub(crate) fn search<'a>(
    t: &'a dyn OneRequest,
    name: &'static str,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let request = t.request(query);
    let result = request.as_ref().and_then(|r| t.kept(&r.url, query, &clock)).map(Ok);
    let run = SearchRun {
        t,
        name,
        state: if request.is_some() && result.is_none() { State::Ask } else { State::Done },
        request: request.unwrap_or_else(|| get(String::new(), "")),
        built: None,
        hops: 0,
        asked: 0,
        result,
        refusal: None,
        query,
        clock,
    };
    TrackerRun::no_login(run, session)
}

/// A GET of `url` that accepts `accept`.
pub(crate) fn get(url: String, accept: &str) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".into(), accept.into())], body: None }
}

/// A POST of the JSON `body` to `url` that accepts JSON.
pub(crate) fn post_json(url: String, body: String) -> Request {
    let json = || "application/json".to_string();
    Request {
        method: Method::Post,
        url,
        headers: vec![("Accept".into(), json()), ("Content-Type".into(), json())],
        body: Some(body),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search of a [`OneRequest`] tracker in progress.
pub struct SearchRun<'a> {
    t: &'a dyn OneRequest,
    name: &'static str,
    /// The next request: the search's, then a redirect's; none sent by a run that starts done.
    request: Request,
    /// The search's URL as built, once a redirect replaced it in `request`.
    built: Option<String>,
    hops: u32,
    /// Times the current request was asked.
    asked: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    refusal: Option<String>,
    query: &'a Query,
    clock: Clock<'a>,
}

impl Steps for SearchRun<'_> {
    fn step(&mut self, _: &mut Session) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                self.asked += 1;
                Step::Request(self.request.clone())
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("{}: stepped while an answer is owed", self.name),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert_eq!(self.state, State::Wait, "{}: an answer nobody asked for", self.name);
        self.state = State::Done;
        if let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty())
            && self.t.follows(resp.status)
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.asked = 0;
            let next = dredgr_engine::release::resolve_url(&self.request.url, location);
            let built = std::mem::replace(&mut self.request.url, next);
            self.built.get_or_insert(built);
            // .NET's client follows a 301, 302 or 303 with a GET and no body (observed Knaben's
            // `redirect-away`).
            if (301..=303).contains(&resp.status) && self.request.method == Method::Post {
                self.request.method = Method::Get;
                self.request.body = None;
                self.request.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            }
            self.state = State::Ask;
            return;
        }
        if self.asked < self.t.asks(resp.status) {
            self.state = State::Ask;
            return;
        }
        self.result = Some(if !self.t.reads(&resp) {
            Err(SearchError::Status(resp.status))
        } else if resp.status == 200 && !self.t.answers_json(resp.header("content-type")) {
            Err(SearchError::Response(format!(
                "{} answered {}, not JSON",
                self.name,
                resp.header("content-type").unwrap_or("no content type")
            )))
        } else {
            let answered = &self.request.url;
            let urls = Urls { built: self.built.as_deref().unwrap_or(answered), answered };
            let (result, refusal) = self.t.read_refusal(resp, urls, self.query, &self.clock);
            self.refusal = refusal;
            result
        });
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }
}

/// A grab of the file at a link: its redirects followed, a magnet given as it is (observed
/// IPTorrents' `grab-magnet`).
pub struct GrabRun {
    headers: Vec<(String, String)>,
    /// The site whose session's cookies each hop on it is asked with, beside `headers`.
    site: Option<String>,
    url: String,
    hops: u32,
    max_hops: u32,
    state: State,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun {
    /// The file at `link`, asked with `headers`; more than `max_hops` redirects fail it.
    pub(crate) fn new(link: &str, headers: Vec<(String, String)>, max_hops: u32) -> GrabRun {
        GrabRun { headers, site: None, url: link.to_string(), hops: 0, max_hops, state: State::Ask, result: None }
    }

    /// The file at `link`, asked with `header` as the `Cookie` header.
    pub(crate) fn with_cookie(header: String, link: &str) -> GrabRun {
        GrabRun::new(link, vec![("Cookie".into(), header)], MAX_REDIRECTS)
    }

    /// The file at `link`, each hop on the site at `base` asked with the session's cookies;
    /// more than `max_hops` redirects fail it.
    pub(crate) fn with_session(base: &str, link: &str, max_hops: u32) -> GrabRun {
        GrabRun { site: Some(base.to_string()), ..GrabRun::new(link, Vec::new(), max_hops) }
    }
}

impl Steps for GrabRun {
    fn step(&mut self, session: &mut Session) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let mut request = match &self.site {
                    Some(base) => crate::formlogin::session_get(base, &self.url, session),
                    None => Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None },
                };
                request.headers.extend(self.headers.iter().cloned());
                Step::Request(request)
            }
            State::Done => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
                Some(Err(e)) => Err(e),
                None => Err(SearchError::Response("the grab ended without a file".into())),
            }),
            State::Wait => panic!("a grab stepped while an answer is owed"),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert_eq!(self.state, State::Wait, "a grab's answer nobody asked for");
        self.state = State::Done;
        match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    self.result = Some(Ok(Grabbed::Magnet(location)));
                } else if self.hops >= self.max_hops {
                    self.result = Some(Err(SearchError::Redirects(format!(
                        "the site redirected the grab more than {} times",
                        self.max_hops
                    ))));
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    self.state = State::Ask;
                }
            }
            200..=299 => self.result = Some(Ok(Grabbed::File(resp))),
            s => self.result = Some(Err(SearchError::Status(s))),
        }
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}
